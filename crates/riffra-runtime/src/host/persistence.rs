use super::HostState;
use super::rig::{RigChangeError, RigHost};
use crate::events::{PluginPersistenceEvent, PluginPersistenceSubscription};
use riffra_core::{CommitSource, DeviceId, EffectOwner, Origin};
use riffra_engine::{
    PluginObservationTarget, PluginStateChanged, PluginStateObserved, RuntimePluginState,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};

pub(super) struct PluginStatePersistenceCoordinator {
    stop: Arc<AtomicBool>,
    project_runtime_on_shutdown: Arc<AtomicBool>,
    pub(super) commands: mpsc::Sender<PluginPersistenceCommand>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

pub(super) enum PluginPersistenceCommand {
    /// Hands the pending observations of one transition to the caller.
    TakePending {
        scope: PendingScope,
        result: mpsc::Sender<TakenChanges>,
    },
    Acknowledge {
        orders: Vec<u64>,
        result: mpsc::Sender<()>,
    },
    DiscardPending {
        result: mpsc::Sender<()>,
    },
}

/// Which pending observations one transition takes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum PendingScope {
    /// The Host's rig snapshots and the device observations of one Project.
    Project(String),
    /// Only the Host's rig snapshots.
    Rig,
}

/// Observations the worker hands to a transition, in arrival order. They stay
/// pending until the caller acknowledges them.
#[derive(Clone, Debug, Default)]
pub(super) struct TakenChanges {
    pub(super) rig: Vec<QueuedRigObservation>,
    pub(super) project: Vec<QueuedTimelineObservation>,
}

#[derive(Clone, Debug)]
pub(super) struct QueuedTimelineObservation {
    pub(super) order: u64,
    pub(super) project_id: String,
    pub(super) owner: EffectOwner,
    pub(super) device_id: DeviceId,
    pub(super) projection_revision: u64,
    pub(super) edit_token: u64,
    pub(super) state: RuntimePluginState,
    pub(super) is_final: bool,
    pub(super) source_plugin_path: Option<String>,
}

/// A Rig editor snapshot waiting for the Host rig lock.
#[derive(Clone, Debug)]
pub(super) struct QueuedRigObservation {
    pub(super) order: u64,
    pub(super) rig_id: String,
    pub(super) device_id: DeviceId,
    pub(super) projection_revision: u64,
    pub(super) edit_token: u64,
    pub(super) state: RuntimePluginState,
    pub(super) is_final: bool,
    pub(super) source_plugin_path: Option<String>,
}

type TimelineObservationKey = (String, EffectOwner, DeviceId);

#[derive(Default)]
struct PendingObservations {
    /// Rig editor snapshots, coalesced per device.
    rig: HashMap<(String, DeviceId), QueuedRigObservation>,
    /// Project device observations, coalesced per device.
    project: HashMap<TimelineObservationKey, QueuedTimelineObservation>,
}

impl PendingObservations {
    /// Returns the observations one transition takes, ordered by arrival.
    fn take(&self, scope: &PendingScope) -> TakenChanges {
        let mut taken = TakenChanges {
            rig: self.rig.values().cloned().collect(),
            project: match scope {
                PendingScope::Project(project_id) => self
                    .project
                    .values()
                    .filter(|queued| &queued.project_id == project_id)
                    .cloned()
                    .collect(),
                PendingScope::Rig => Vec::new(),
            },
        };
        taken.rig.sort_by_key(|queued| queued.order);
        taken.project.sort_by_key(|queued| queued.order);
        taken
    }

    fn retain_stored(&mut self, orders: &[u64]) {
        self.rig.retain(|_, queued| !orders.contains(&queued.order));
        self.project
            .retain(|_, queued| !orders.contains(&queued.order));
    }
}

impl PluginStatePersistenceCoordinator {
    pub(super) fn start(
        state: std::sync::Weak<HostState>,
        subscription: Option<PluginPersistenceSubscription>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let project_runtime_on_shutdown = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let worker_project_runtime = Arc::clone(&project_runtime_on_shutdown);
        let (commands, command_receiver) = mpsc::channel();
        let worker = subscription.and_then(|subscription| {
            std::thread::Builder::new()
                .name("riffra-plugin-state-persistence".into())
                .spawn(move || {
                    let mut pending = PendingObservations::default();
                    let mut next_order = 0;
                    loop {
                        while let Ok(command) = command_receiver.try_recv() {
                            match command {
                                PluginPersistenceCommand::TakePending { scope, result } => {
                                    drain_subscription(
                                        &subscription,
                                        &mut pending,
                                        &mut next_order,
                                    );
                                    let _ = result.send(pending.take(&scope));
                                }
                                PluginPersistenceCommand::Acknowledge { orders, result } => {
                                    pending.retain_stored(&orders);
                                    let _ = result.send(());
                                }
                                PluginPersistenceCommand::DiscardPending { result } => {
                                    while let Ok(event) = subscription.try_recv() {
                                        if matches!(event, PluginPersistenceEvent::RuntimeRestarted)
                                            && let Some(state) = state.upgrade()
                                            && let Err(error) = state.sync_plugin_observations()
                                        {
                                            tracing::error!(%error, "plugin observations could not be synchronized after runtime restart");
                                        }
                                    }
                                    pending = PendingObservations::default();
                                    let _ = result.send(());
                                }
                            }
                        }
                        if worker_stop.load(Ordering::Acquire) {
                            drain_subscription(&subscription, &mut pending, &mut next_order);
                            flush_plugin_observations(
                                &state,
                                &mut pending,
                                true,
                                worker_project_runtime.load(Ordering::Acquire),
                            );
                            break;
                        }
                        match subscription.recv_timeout(std::time::Duration::from_millis(24)) {
                            Ok(PluginPersistenceEvent::RuntimeRestarted) => {
                                if let Some(state) = state.upgrade()
                                    && let Err(error) = state.sync_plugin_observations()
                                {
                                    tracing::error!(%error, "plugin observations could not be synchronized after runtime restart");
                                }
                                pending = PendingObservations::default();
                            }
                            Ok(PluginPersistenceEvent::Observed(event)) => {
                                let final_state = event.is_final;
                                collect_observation(&mut pending, event, &mut next_order);
                                if final_state {
                                    flush_plugin_observations(
                                        &state,
                                        &mut pending,
                                        false,
                                        true,
                                    );
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {
                                flush_plugin_observations(&state, &mut pending, false, true);
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                flush_plugin_observations(
                                    &state,
                                    &mut pending,
                                    true,
                                    worker_project_runtime.load(Ordering::Acquire),
                                );
                                break;
                            }
                        }
                    }
                })
                .ok()
        });
        Self {
            stop,
            project_runtime_on_shutdown,
            commands,
            worker: Mutex::new(worker),
        }
    }

    pub(super) fn shutdown(self, project_runtime: bool) {
        self.project_runtime_on_shutdown
            .store(project_runtime, Ordering::Release);
        self.stop.store(true, Ordering::Release);
        if let Ok(mut worker) = self.worker.lock()
            && let Some(worker) = worker.take()
        {
            let _ = worker.join();
        }
    }
}

fn drain_subscription(
    subscription: &PluginPersistenceSubscription,
    pending: &mut PendingObservations,
    next_order: &mut u64,
) {
    while let Ok(event) = subscription.try_recv() {
        match event {
            PluginPersistenceEvent::RuntimeRestarted => {
                *pending = PendingObservations::default();
            }
            PluginPersistenceEvent::Observed(event) => {
                collect_observation(pending, event, next_order);
            }
        }
    }
}

fn collect_observation(
    pending: &mut PendingObservations,
    event: PluginStateObserved,
    next_order: &mut u64,
) {
    let order = *next_order;
    let PluginStateObserved {
        target,
        projection_revision,
        edit_token,
        state,
        is_final,
        source_plugin_path,
    } = event;
    match target {
        PluginObservationTarget::Timeline {
            project_id,
            owner,
            device_id,
        } => {
            let key = (project_id.clone(), owner.clone(), device_id.clone());
            pending.project.insert(
                key,
                QueuedTimelineObservation {
                    order,
                    project_id,
                    owner,
                    device_id,
                    projection_revision,
                    edit_token,
                    state,
                    is_final,
                    source_plugin_path,
                },
            );
        }
        PluginObservationTarget::Rig { rig_id, device_id } => {
            let key = (rig_id.clone(), device_id.clone());
            pending.rig.insert(
                key,
                QueuedRigObservation {
                    order,
                    rig_id,
                    device_id,
                    projection_revision,
                    edit_token,
                    state,
                    is_final,
                    source_plugin_path,
                },
            );
        }
    }
    *next_order = (*next_order).saturating_add(1);
}

impl HostState {
    pub(super) fn take_pending_plugin_changes(
        &self,
        writer: &mut riffra_host::open_project::ProjectWriter<'_>,
    ) -> Result<(), riffra_control::ProtocolError> {
        self.take_pending_plugin_changes_inner(writer, true)
    }

    pub(super) fn take_closing_plugin_changes(
        &self,
        writer: &mut riffra_host::open_project::ProjectWriter<'_>,
    ) -> Result<(), riffra_control::ProtocolError> {
        self.take_pending_plugin_changes_inner(writer, false)
    }

    fn take_pending_plugin_changes_inner(
        &self,
        writer: &mut riffra_host::open_project::ProjectWriter<'_>,
        project_runtime: bool,
    ) -> Result<(), riffra_control::ProtocolError> {
        let Some(taken) = self.take_pending_changes(PendingScope::Project(
            writer.project().core.project_id().to_owned(),
        ))?
        else {
            return Ok(());
        };
        let mut orders = Vec::new();
        let mut failure = None;
        for change in taken.rig {
            match self.try_apply_rig_plugin_change(&change) {
                Ok(()) => orders.push(change.order),
                // A rig command owns the lock across its audio transition; the
                // observation stays pending for the next flush.
                Err(RigChangeError::Busy) => {}
                Err(RigChangeError::Failed(error)) => {
                    failure = Some(super::control::command_error(error));
                    break;
                }
            }
        }
        for change in taken.project {
            if failure.is_some() {
                break;
            }
            let order = change.order;
            match self.apply_timeline_observation(writer, change, project_runtime) {
                Ok(()) => orders.push(order),
                Err(error) => failure = Some(super::control::command_error(error)),
            }
        }
        self.acknowledge_plugin_changes(orders)?;
        failure.map_or(Ok(()), Err)
    }

    /// Stores the rig observations pending after a rig editor was closed.
    pub(super) fn take_pending_rig_changes(
        &self,
        host: &RigHost,
    ) -> Result<(), riffra_control::ProtocolError> {
        let Some(taken) = self.take_pending_changes(PendingScope::Rig)? else {
            return Ok(());
        };
        let mut orders = Vec::new();
        let mut failure = None;
        for change in taken.rig {
            match host.apply_plugin_change(
                &change,
                self.plugin_observations.as_ref(),
                self.runtime_generation(),
            ) {
                Ok(()) => orders.push(change.order),
                Err(error) => {
                    failure = Some(super::control::command_error(error));
                    break;
                }
            }
        }
        self.acknowledge_plugin_changes(orders)?;
        failure.map_or(Ok(()), Err)
    }

    pub(super) fn discard_pending_plugin_observations(
        &self,
    ) -> Result<(), riffra_control::ProtocolError> {
        let Some(commands) = self.plugin_persistence_commands()? else {
            return Ok(());
        };
        let (result, receiver) = mpsc::channel();
        commands
            .send(PluginPersistenceCommand::DiscardPending { result })
            .map_err(|_| {
                super::control::command_error("plugin persistence worker is unavailable")
            })?;
        receiver.recv().map_err(|_| {
            super::control::command_error("plugin persistence worker stopped unexpectedly")
        })
    }

    fn take_pending_changes(
        &self,
        scope: PendingScope,
    ) -> Result<Option<TakenChanges>, riffra_control::ProtocolError> {
        let Some(commands) = self.plugin_persistence_commands()? else {
            return Ok(None);
        };
        let (result, receiver) = mpsc::channel();
        commands
            .send(PluginPersistenceCommand::TakePending { scope, result })
            .map_err(|_| {
                super::control::command_error("plugin persistence worker is unavailable")
            })?;
        receiver.recv().map(Some).map_err(|_| {
            super::control::command_error("plugin persistence worker stopped unexpectedly")
        })
    }

    fn acknowledge_plugin_changes(
        &self,
        orders: Vec<u64>,
    ) -> Result<(), riffra_control::ProtocolError> {
        let Some(commands) = self.plugin_persistence_commands()? else {
            return Ok(());
        };
        let (result, receiver) = mpsc::channel();
        commands
            .send(PluginPersistenceCommand::Acknowledge { orders, result })
            .map_err(|_| {
                super::control::command_error("plugin persistence worker is unavailable")
            })?;
        receiver.recv().map_err(|_| {
            super::control::command_error("plugin persistence worker stopped unexpectedly")
        })
    }

    fn plugin_persistence_commands(
        &self,
    ) -> Result<Option<mpsc::Sender<PluginPersistenceCommand>>, riffra_control::ProtocolError> {
        Ok(self
            .plugin_persistence_commands
            .lock()
            .map_err(|_| super::control::command_error("plugin persistence lock was poisoned"))?
            .clone())
    }

    fn apply_timeline_observation(
        &self,
        writer: &mut riffra_host::open_project::ProjectWriter<'_>,
        observation: QueuedTimelineObservation,
        project_runtime: bool,
    ) -> Result<(), String> {
        self.sync_plugin_observations()?;
        if self
            .plugin_observations
            .timeline_observation_stale(
                &observation.owner,
                &observation.device_id,
                observation.projection_revision,
            )
            .map_err(|error| error.to_string())?
        {
            tracing::debug!(project_id = %observation.project_id, device_id = %observation.device_id,
                "discarding a stale plugin state observation");
            return Ok(());
        }
        let canonical = writer.project().core.canonical_state();
        let Ok(device) = canonical
            .session
            .arrangement
            .device(&observation.owner, &observation.device_id)
        else {
            tracing::debug!(project_id = %observation.project_id, device_id = %observation.device_id,
                "discarding plugin state captured before the device left the runtime graph");
            return Ok(());
        };
        let Some(plugin) = device.plugin() else {
            tracing::debug!(project_id = %observation.project_id, device_id = %observation.device_id,
                "discarding plugin state captured before the device left the runtime graph");
            return Ok(());
        };
        let bypassed = device.bypassed();
        if observation
            .source_plugin_path
            .as_deref()
            .is_some_and(|path| !path.is_empty() && path != plugin.path)
        {
            tracing::debug!(project_id = %observation.project_id, device_id = %observation.device_id,
                "discarding plugin state captured for another plugin");
            return Ok(());
        }
        if plugin_state_matches(plugin, &observation.state) {
            self.plugin_observations
                .record_timeline_token(
                    observation.owner.clone(),
                    observation.device_id.clone(),
                    observation.edit_token,
                )
                .map_err(|error| error.to_string())?;
            self.confirm_final_plugin_state(&observation, bypassed);
            return Ok(());
        }
        let committed = writer
            .commit_as(
                plugin_state_source(&observation.owner, &observation.device_id),
                |mut app| {
                    app.apply_plugin_observation(
                        &observation.owner,
                        &observation.device_id,
                        observation.state.parameter_values.clone(),
                        observation.state.state_data.clone(),
                        observation.state.program_index,
                    )
                },
            )
            .map_err(|error| error.to_string())?;
        let options = if project_runtime {
            super::control::PublishOptions::RUNTIME
        } else {
            super::control::PublishOptions::PERSISTENCE_ONLY
        };
        self.finalize_plugin_observation_commit(
            committed,
            options,
            observation.owner.clone(),
            observation.device_id.clone(),
            observation.edit_token,
        );
        self.confirm_final_plugin_state(&observation, bypassed);
        Ok(())
    }

    fn confirm_final_plugin_state(&self, observation: &QueuedTimelineObservation, bypassed: bool) {
        if !observation.is_final {
            return;
        }
        self.events
            .emit(crate::HostEvent::PluginStateSaved(PluginStateChanged {
                project_id: observation.project_id.clone(),
                owner: observation.owner.clone(),
                device_id: observation.device_id.clone(),
                parameter_values: observation.state.parameter_values.clone(),
                state_data: observation.state.state_data.clone(),
                bypassed,
                arrangement_revision: observation.projection_revision,
                source_plugin_path: observation.source_plugin_path.clone(),
            }));
    }
}

fn plugin_state_matches(plugin: &riffra_core::Vst3Plugin, state: &RuntimePluginState) -> bool {
    let canonical_state_data = plugin
        .state_data
        .as_deref()
        .filter(|value| !value.is_empty());
    let runtime_state_data = state
        .state_data
        .as_deref()
        .filter(|value| !value.is_empty());
    plugin.parameter_values == state.parameter_values
        && canonical_state_data == runtime_state_data
        && plugin.program_index == state.program_index
}

/// Returns the source of the revision that stores one device's plugin state.
/// Successive states of the same device merge into one revision.
fn plugin_state_source(owner: &riffra_core::EffectOwner, device_id: &DeviceId) -> CommitSource {
    let owner = match owner {
        riffra_core::EffectOwner::Track { id } => format!("track:{id}"),
        riffra_core::EffectOwner::Bus { id } => format!("bus:{id}"),
        riffra_core::EffectOwner::Master => "master".to_owned(),
    };
    CommitSource {
        origin: Origin::Person,
        action: "plugin.state".into(),
        coalesce: Some(format!("plugin:{owner}:{device_id}")),
        replace_head: None,
    }
}

fn flush_plugin_observations(
    state: &std::sync::Weak<HostState>,
    pending: &mut PendingObservations,
    final_flush: bool,
    project_runtime: bool,
) {
    let Some(state) = state.upgrade() else {
        *pending = PendingObservations::default();
        return;
    };

    // Rig state belongs to the Host, not to the active Project. Saving it
    // never takes the Project write lock, so an open rig editor cannot starve
    // Project edits with its periodic snapshots.
    let mut rig_changes = pending.rig.drain().collect::<Vec<_>>();
    rig_changes.sort_by_key(|(_, change)| change.order);
    for (key, change) in rig_changes {
        match state.try_apply_rig_plugin_change(&change) {
            Ok(()) => {}
            // A rig command holds the lock while it opens the rig; the next
            // flush retries the snapshot.
            Err(RigChangeError::Busy) => {
                pending.rig.insert(key, change);
            }
            Err(RigChangeError::Failed(error)) => {
                tracing::warn!(%error, "Host rig plugin state persistence failed");
            }
        }
    }
    if pending.project.is_empty() {
        return;
    }

    let mut writer = if final_flush {
        state
            .project
            .write(CommitSource::new(Origin::Person, "plugin.state"))
    } else {
        match state
            .project
            .try_write(CommitSource::new(Origin::Person, "plugin.state"))
        {
            Some(writer) => writer,
            None => return,
        }
    };
    let active_project = writer.project().core.project_id().to_owned();
    let mut project_changes = pending.project.drain().collect::<Vec<_>>();
    project_changes.sort_by_key(|(_, change)| change.order);
    for (_key, change) in project_changes {
        if change.project_id != active_project {
            continue;
        }
        if let Err(error) = state.apply_timeline_observation(&mut writer, change, project_runtime) {
            tracing::warn!(%error, "Host plugin state persistence failed");
        }
    }
    drop(writer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::tests::try_recv;
    use crate::host::PublishOptions;
    use riffra_core::{CreativeSession, EffectDevice, Track};

    fn plugin_host() -> (std::path::PathBuf, Arc<HostState>) {
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-observation-{}",
            riffra_core::new_instance_id()
        ));
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:1".try_into().unwrap(), "Track".into());
        let mut effect = EffectDevice::new(
            "device:1".try_into().unwrap(),
            "Effect".into(),
            "effect.vst3".into(),
        )
        .unwrap();
        effect.as_vst3_mut().unwrap().parameter_values = vec![0.0];
        track.effects.push(effect);
        session.arrangement.tracks.push(track);
        let host = HostState::for_test(
            &root,
            session,
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        (root, host)
    }

    fn timeline_observation(
        project_id: &str,
        projection_revision: u64,
        edit_token: u64,
        parameter_values: Vec<f32>,
        state_data: Option<&str>,
        program_index: Option<u32>,
        is_final: bool,
    ) -> QueuedTimelineObservation {
        QueuedTimelineObservation {
            order: 0,
            project_id: project_id.into(),
            owner: EffectOwner::Track {
                id: "track:1".try_into().unwrap(),
            },
            device_id: "device:1".try_into().unwrap(),
            projection_revision,
            edit_token,
            state: RuntimePluginState {
                parameter_values,
                state_data: state_data.map(str::to_owned),
                program_index,
                bypassed: false,
            },
            is_final,
            source_plugin_path: Some("effect.vst3".into()),
        }
    }

    #[test]
    fn timeline_observation_persists_state_and_confirms_the_final_snapshot() {
        // Arrange
        let (root, state) = plugin_host();
        let project_id = state.project.read().canonical.project_id.clone();
        let events = state.event_hub.subscribe().unwrap();
        let observed = timeline_observation(
            &project_id,
            4,
            7,
            vec![0.5],
            Some("c3RhdGU="),
            Some(2),
            true,
        );

        // Act
        let mut writer = state.project.write(crate::test_support::commit_source());
        state
            .apply_timeline_observation(&mut writer, observed, false)
            .unwrap();
        drop(writer);

        // Assert
        let saved = state.project.read().canonical.clone();
        let plugin = saved.session.arrangement.tracks[0].effects[0]
            .as_vst3()
            .unwrap();
        assert_eq!(plugin.parameter_values, [0.5]);
        assert_eq!(plugin.state_data.as_deref(), Some("c3RhdGU="));
        assert_eq!(plugin.program_index, Some(2));
        assert!(!saved.session.arrangement.tracks[0].effects[0].bypassed);
        assert!(
            std::iter::from_fn(|| try_recv(&events).ok())
                .any(|frame| frame.event == "plugin-state-saved")
        );
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn editor_observations_project_the_latest_token_and_discard_stale_revisions() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-observation-projection-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let plugin_path = root.join("effect.vst3");
        std::fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:1".try_into().unwrap(), "Track".into());
        let mut effect = EffectDevice::new(
            "device:1".try_into().unwrap(),
            "Effect".into(),
            plugin_path.clone(),
        )
        .unwrap();
        effect.as_vst3_mut().unwrap().parameter_values = vec![0.0];
        track.effects.push(effect);
        session.arrangement.tracks.push(track);
        let state = HostState::for_test(
            &root,
            session,
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        let project_id = state.project.read().canonical.project_id.clone();
        let owner = EffectOwner::Track {
            id: "track:1".try_into().unwrap(),
        };
        let device_id: DeviceId = "device:1".try_into().unwrap();
        let projection = || {
            let canonical = state.project.read().canonical.clone();
            let projected = state
                .project_live_session(&project_id, &canonical.session, &canonical.work)
                .unwrap();
            let riffra_engine::execution::GraphEffectDevice::Vst3 { state: plugin, .. } =
                &projected.snapshot.graph.tracks[0].effects[0]
            else {
                panic!("expected a VST3 effect");
            };
            plugin.clone()
        };
        let observe = |revision: u64, token: u64, values: Vec<f32>| {
            let mut observed = timeline_observation(
                &project_id,
                revision,
                token,
                values,
                Some("c3RhdGU="),
                None,
                false,
            );
            observed.source_plugin_path = Some(plugin_path.clone());
            observed
        };

        // A non-editor change sets the device's stale floor.
        let mut writer = state.project.write(crate::test_support::commit_source());
        let committed = writer
            .commit(|mut app| app.set_device_parameter(&owner, &device_id, 0, 0.1))
            .unwrap();
        drop(writer);
        let (mutation, _) = state.finalize_commit(committed, PublishOptions::RUNTIME);
        let floor_revision = mutation.canonical.session.arrangement.revision;

        // Act: the first editor observation is committed and carried by the next projection.
        let mut writer = state.project.write(crate::test_support::commit_source());
        state
            .apply_timeline_observation(
                &mut writer,
                observe(floor_revision + 1, 4, vec![0.25]),
                false,
            )
            .unwrap();
        drop(writer);

        // Assert
        let first = projection();
        assert_eq!(first.acknowledged_edit_token, Some(4));
        assert_eq!(first.parameter_values, [0.25]);
        let state_file = first.state_file_path.clone();

        // Act: a later observation replaces the acknowledged token.
        let mut writer = state.project.write(crate::test_support::commit_source());
        state
            .apply_timeline_observation(
                &mut writer,
                observe(floor_revision + 2, 7, vec![0.75]),
                false,
            )
            .unwrap();
        drop(writer);

        // Assert
        let latest = projection();
        assert_eq!(latest.acknowledged_edit_token, Some(7));
        assert_eq!(latest.parameter_values, [0.75]);
        assert_eq!(latest.state_file_path, state_file);

        // Act: an observation older than the stale floor is discarded.
        let mut writer = state.project.write(crate::test_support::commit_source());
        state
            .apply_timeline_observation(
                &mut writer,
                observe(floor_revision - 1, 9, vec![0.5]),
                false,
            )
            .unwrap();
        drop(writer);

        // Assert
        let canonical = state.project.read().canonical.clone();
        assert_eq!(
            canonical.session.arrangement.tracks[0].effects[0]
                .as_vst3()
                .unwrap()
                .parameter_values,
            [0.75]
        );
        let stale = projection();
        assert_eq!(stale.acknowledged_edit_token, Some(7));
        assert_eq!(stale.parameter_values, [0.75]);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn stale_observations_are_discarded() {
        // Arrange
        let (root, state) = plugin_host();
        let project_id = state.project.read().canonical.project_id.clone();
        let events = state.event_hub.subscribe().unwrap();
        let owner = EffectOwner::Track {
            id: "track:1".try_into().unwrap(),
        };
        let device_id: DeviceId = "device:1".try_into().unwrap();
        state.plugin_observations.sync_generation(0).unwrap();
        state
            .plugin_observations
            .clear_timeline_devices(&[(owner, device_id)], 5)
            .unwrap();

        // Act
        let mut writer = state.project.write(crate::test_support::commit_source());
        let stale = timeline_observation(&project_id, 4, 1, vec![0.5], None, None, true);
        state
            .apply_timeline_observation(&mut writer, stale, false)
            .unwrap();
        drop(writer);

        // Assert
        let canonical = state.project.read().canonical.clone();
        assert_eq!(canonical.sequence, 0);
        assert_eq!(
            canonical.session.arrangement.tracks[0].effects[0]
                .as_vst3()
                .unwrap()
                .parameter_values,
            [0.0]
        );
        assert!(
            std::iter::from_fn(|| try_recv(&events).ok())
                .all(|frame| frame.event != "plugin-state-saved")
        );
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn foreign_project_observations_are_filtered_by_take_and_flush() {
        // Arrange
        let (root, state) = plugin_host();
        let project_id = state.project.read().canonical.project_id.clone();
        let events = state.event_hub.subscribe().unwrap();
        let active = timeline_observation(&project_id, 5, 1, vec![0.5], None, None, true);
        let foreign = timeline_observation("other-project", 5, 2, vec![0.75], None, None, true);
        let key = |observation: &QueuedTimelineObservation| {
            (
                observation.project_id.clone(),
                observation.owner.clone(),
                observation.device_id.clone(),
            )
        };
        let mut pending = PendingObservations::default();
        pending.project.insert(key(&active), active.clone());
        pending.project.insert(key(&foreign), foreign.clone());

        // Act
        let taken = pending.take(&PendingScope::Project(project_id.clone()));
        pending = PendingObservations::default();
        pending.project.insert(key(&foreign), foreign);
        flush_plugin_observations(&Arc::downgrade(&state), &mut pending, true, false);

        // Assert
        assert_eq!(taken.project.len(), 1);
        assert_eq!(taken.project[0].project_id, project_id);
        assert!(pending.project.is_empty());
        assert_eq!(state.project.read().canonical.sequence, 0);
        assert!(
            std::iter::from_fn(|| try_recv(&events).ok())
                .all(|frame| frame.event != "plugin-state-saved")
        );
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_rig_observation_reaches_the_rig_store_while_the_rig_is_locked() {
        // Arrange
        let (root, state) = plugin_host();
        let worker = PluginStatePersistenceCoordinator::start(
            Arc::downgrade(&state),
            state.event_hub.subscribe_plugin_persistence(),
        );
        *state.plugin_persistence_commands.lock().unwrap() = Some(worker.commands.clone());
        let mut rig = riffra_core::Rig::create("Live".into(), 0).unwrap();
        let device_id = rig
            .add_effect("Effect".into(), "effect.vst3".into())
            .unwrap();
        let store = riffra_host::RigStore::new(&root);
        store.save(&rig).unwrap();
        let revision = 3;
        state.rig.lock().unwrap().revision = revision;
        state.rig.lock().unwrap().active = Some(super::super::rig::ActiveRig {
            id: rig.id.clone(),
            revision,
            effects: Vec::new(),
        });
        let host = state.rig.lock().unwrap();
        state
            .events
            .emit(crate::HostEvent::PluginStateObserved(PluginStateObserved {
                target: PluginObservationTarget::Rig {
                    rig_id: rig.id.clone(),
                    device_id: device_id.clone(),
                },
                projection_revision: revision,
                edit_token: 2,
                state: RuntimePluginState {
                    parameter_values: vec![0.5],
                    state_data: Some("preset".into()),
                    program_index: None,
                    bypassed: false,
                },
                is_final: true,
                source_plugin_path: Some("effect.vst3".into()),
            }));
        assert!(
            store.load(&rig.id).unwrap().effects[0]
                .as_vst3()
                .unwrap()
                .parameter_values
                .is_empty()
        );

        // Act
        state.take_pending_rig_changes(&host).unwrap();
        drop(host);

        // Assert
        let stored = store.load(&rig.id).unwrap();
        assert_eq!(stored.effects[0].as_vst3().unwrap().parameter_values, [0.5]);
        assert_eq!(
            stored.effects[0].as_vst3().unwrap().state_data.as_deref(),
            Some("preset")
        );
        worker.shutdown(true);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }
}
