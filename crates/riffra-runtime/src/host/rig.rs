//! Host-owned rig state and rig commands.
//!
//! Rigs are independent of the active Project. Their edits never enter the
//! canonical Session, history, or undo, and they keep playing across Project
//! switches.

use super::control::{audio_error, command_error};
use super::observations::PluginObservations;
use super::*;
use riffra_api::ControlOutput;
use riffra_api::output::RigState;
use riffra_api::params::{
    RigCreateParams, RigDeviceBypassParams, RigDeviceParams, RigEditorOpenParams,
    RigEffectAddParams, RigEffectReorderParams, RigUpdateParams,
};
use riffra_core::{Rig, RigPatch};
use riffra_engine::audio::RigProjectionDriver;
use riffra_engine::execution::{RigProjection, project_rig};
use riffra_host::RigStore;
use std::path::Path;
use std::sync::MutexGuard;
use std::time::Duration;

/// Budget for capturing the closing state of a rig editor before its chain is
/// rebuilt.
const RIG_EDITOR_CLOSE_TIMEOUT: Duration = Duration::from_secs(30);

/// One rig currently playing and the revision of its execution projection.
pub(super) struct ActiveRig {
    pub(super) id: String,
    pub(super) revision: u64,
    /// Device identities and plugin paths the prepared chain was built from.
    pub(super) effects: Vec<(String, String)>,
}

/// Why a captured rig snapshot could not be stored.
#[derive(Debug)]
pub(super) enum RigChangeError {
    /// A rig command holds the lock across its audio transition.
    Busy,
    Failed(String),
}

/// Rig storage and playback state owned by one Host.
pub(super) struct RigHost {
    pub(super) store: RigStore,
    pub(super) active: Option<ActiveRig>,
    /// Monotonic projection revision used to discard stale editor events.
    pub(super) revision: u64,
}

impl RigHost {
    pub(super) fn new(data_root: &Path) -> Self {
        Self {
            store: RigStore::new(data_root),
            active: None,
            revision: 0,
        }
    }

    fn state(&self) -> Result<RigState, ProtocolError> {
        let rigs = self
            .store
            .list()
            .map_err(|error| command_error(format!("rigs could not be listed: {error}")))?;
        let last_played_rig_id = self
            .store
            .last_played()
            .map_err(|error| command_error(format!("rig state could not be read: {error}")))?
            .filter(|rig_id| rigs.iter().any(|rig| &rig.id == rig_id));
        Ok(crate::client_state::rig_state(
            rigs,
            self.active.as_ref().map(|active| active.id.clone()),
            last_played_rig_id,
        ))
    }

    /// Stores a state snapshot captured from a rig's native editor.
    ///
    /// The snapshot carries the plugin state the editor changed. Bypass is not
    /// part of it: the Host owns bypass and sends it with every projection.
    pub(super) fn apply_plugin_change(
        &self,
        observed: &riffra_engine::PluginStateObserved,
        observations: &PluginObservations,
        generation: u64,
    ) -> Result<(), String> {
        let riffra_engine::PluginObservationTarget::Rig { rig_id, device_id } = &observed.target
        else {
            return Ok(());
        };
        let active_matches = self.active.as_ref().is_some_and(|active| {
            active.id == *rig_id && active.revision == observed.projection_revision
        });
        // The closing snapshot is written before the sidecar acknowledges the
        // stop, but persistence may run after the Host cleared the active rig.
        let stopped_final = observed.is_final
            && self.active.is_none()
            && self.revision == observed.projection_revision;
        if !active_matches && !stopped_final {
            return Ok(());
        }
        let mut rig = match self.store.load(rig_id) {
            Ok(rig) => rig,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("rig could not be loaded: {error}")),
        };
        let Some(device) = rig.effects.iter().find(|device| device.id == *device_id) else {
            return Ok(());
        };
        let Some(plugin) = device.as_vst3() else {
            return Ok(());
        };
        if observed
            .source_plugin_path
            .as_deref()
            .is_some_and(|path| !path.is_empty() && path != plugin.path)
        {
            tracing::debug!(rig_id = %rig_id, device_id = %device_id,
                "discarding rig plugin state captured for another plugin");
            return Ok(());
        }
        let canonical_state_data = plugin.state_data.as_deref().filter(|v| !v.is_empty());
        let runtime_state_data = observed
            .state
            .state_data
            .as_deref()
            .filter(|v| !v.is_empty());
        let same_state = plugin.parameter_values == observed.state.parameter_values
            && canonical_state_data == runtime_state_data
            && plugin.program_index == observed.state.program_index;
        if !same_state {
            let bypassed = device.bypassed;
            rig.apply_plugin_state(
                device_id,
                observed.state.parameter_values.clone(),
                observed.state.state_data.clone(),
                observed.state.program_index,
                bypassed,
            )?;
            save_rig(&self.store, &rig).map_err(|error| error.message)?;
        }
        observations
            .sync_generation(generation)
            .map_err(|error| error.to_string())?;
        observations
            .record_rig_token(rig_id, device_id.clone(), observed.edit_token)
            .map_err(|error| error.to_string())?;
        Ok(())
    }
}

/// Device identities and plugin paths of one projection, in chain order.
fn projected_effects(projection: &RigProjection) -> Vec<(String, String)> {
    projection
        .effects
        .iter()
        .map(|effect| (effect.id().to_owned(), effect.implementation()))
        .collect()
}

/// Copies the plugin state persisted by pending editor snapshots onto the
/// desired rig without changing its structure or bypass flags.
fn merge_stored_runtime_state(rig: &mut Rig, host: &RigHost) {
    let Ok(stored) = host.store.load(&rig.id) else {
        return;
    };
    for device in &mut rig.effects {
        let Some(stored_device) = stored
            .effects
            .iter()
            .find(|candidate| candidate.id == device.id)
        else {
            continue;
        };
        let (Some(plugin), Some(stored_plugin)) = (device.as_vst3_mut(), stored_device.as_vst3())
        else {
            continue;
        };
        if plugin.path != stored_plugin.path {
            continue;
        }
        plugin
            .parameter_values
            .clone_from(&stored_plugin.parameter_values);
        plugin.state_data.clone_from(&stored_plugin.state_data);
    }
}

impl HostState {
    fn lock_rig(&self) -> Result<MutexGuard<'_, RigHost>, ProtocolError> {
        self.rig
            .lock()
            .map_err(|_| command_error("rig lock was poisoned"))
    }

    pub(super) fn rig_state(&self) -> Result<RigState, ProtocolError> {
        self.lock_rig()?.state()
    }

    fn emit_rig_state(&self, state: &RigState) {
        self.events
            .emit(crate::HostEvent::RigStateChanged(state.clone()));
    }

    /// Loads a rig and applies it to the realtime engine.
    ///
    /// A projection that rebuilds the prepared chain replaces the instances an
    /// open editor edits, so the editor is closed and its closing snapshot
    /// stored first. Snapshots the persistence worker still holds are stored
    /// before the revision moves: they carry the revision the sidecar has, and
    /// the next revision would discard them as stale. The returned projection
    /// carries every stored snapshot.
    fn apply_rig_projection(&self, host: &mut RigHost, rig: Rig) -> Result<Rig, ProtocolError> {
        let revision = host.revision.saturating_add(1);
        self.take_pending_rig_changes(host)?;
        let mut rig = rig;
        merge_stored_runtime_state(&mut rig, host);
        let mut projection: RigProjection =
            project_rig(&rig, revision, &self.data_root).map_err(|error| {
                command_error(format!("rig plugin state could not be prepared: {error}"))
            })?;
        if host.active.as_ref().is_some_and(|active| {
            active.id != rig.id || active.effects != projected_effects(&projection)
        }) {
            self.settle_rig_editor(host)?;
            merge_stored_runtime_state(&mut rig, host);
            projection = project_rig(&rig, revision, &self.data_root).map_err(|error| {
                command_error(format!("rig plugin state could not be prepared: {error}"))
            })?;
        }
        self.plugin_observations
            .inject_rig_tokens(&mut projection, self.runtime_generation())
            .map_err(|error| command_error(error.to_string()))?;
        self.audio.open_rig(&projection).map_err(audio_error)?;
        host.revision = revision;
        host.active = Some(ActiveRig {
            id: rig.id.clone(),
            revision,
            effects: projected_effects(&projection),
        });
        Ok(rig)
    }

    /// Closes the rig editor and stores its closing snapshot.
    fn settle_rig_editor(&self, host: &mut RigHost) -> Result<(), ProtocolError> {
        self.audio
            .ephemeral()
            .close_rig_editor(RIG_EDITOR_CLOSE_TIMEOUT)
            .map_err(audio_error)?;
        self.take_pending_rig_changes(host)
    }

    /// Stores a captured rig snapshot without waiting for a rig command that
    /// holds the lock across its audio transition.
    pub(super) fn try_apply_rig_plugin_change(
        &self,
        observed: &riffra_engine::PluginStateObserved,
    ) -> Result<(), RigChangeError> {
        match self.rig.try_lock() {
            Ok(host) => host
                .apply_plugin_change(
                    observed,
                    self.plugin_observations.as_ref(),
                    self.runtime_generation(),
                )
                .map_err(RigChangeError::Failed),
            Err(std::sync::TryLockError::WouldBlock) => Err(RigChangeError::Busy),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                Err(RigChangeError::Failed("rig lock was poisoned".into()))
            }
        }
    }

    /// Applies one edit to a stored rig, saves it, and re-projects it when it is
    /// the rig that plays.
    fn edit_rig(
        &self,
        rig_id: &str,
        edit: impl FnOnce(&mut Rig) -> Result<(), ProtocolError>,
    ) -> Result<ControlOutput, ProtocolError> {
        let mut host = self.lock_rig()?;
        let mut rig = load_rig(&host, rig_id)?;
        edit(&mut rig)?;
        let rig = if host
            .active
            .as_ref()
            .is_some_and(|active| active.id == rig.id)
        {
            self.apply_rig_projection(&mut host, rig)?
        } else {
            rig
        };
        save_rig(&host.store, &rig)?;
        let state = host.state()?;
        self.emit_rig_state(&state);
        Ok(ControlOutput::RigState(state))
    }

    pub(super) fn create_rig(
        &self,
        params: RigCreateParams,
    ) -> Result<ControlOutput, ProtocolError> {
        let rig = Rig::create(params.name, params.channel_index).map_err(invalid_rig_request)?;
        let host = self.lock_rig()?;
        save_rig(&host.store, &rig)?;
        let state = host.state()?;
        self.emit_rig_state(&state);
        Ok(ControlOutput::RigState(state))
    }

    pub(super) fn update_rig(
        &self,
        params: RigUpdateParams,
    ) -> Result<ControlOutput, ProtocolError> {
        let RigUpdateParams {
            rig_id,
            name,
            channel_index,
            gain_db,
        } = params;
        self.edit_rig(&rig_id, |rig| {
            rig.update(RigPatch {
                name,
                channel_index,
                gain_db,
            })
            .map_err(invalid_rig_request)
        })
    }

    pub(super) fn duplicate_rig(
        &self,
        params: riffra_api::params::RigIdParams,
    ) -> Result<ControlOutput, ProtocolError> {
        let host = self.lock_rig()?;
        let duplicate = load_rig(&host, &params.rig_id)?
            .duplicate()
            .map_err(invalid_rig_request)?;
        save_rig(&host.store, &duplicate)?;
        let state = host.state()?;
        self.emit_rig_state(&state);
        Ok(ControlOutput::RigState(state))
    }

    pub(super) fn delete_rig(
        &self,
        params: riffra_api::params::RigIdParams,
    ) -> Result<ControlOutput, ProtocolError> {
        let mut host = self.lock_rig()?;
        self.plugin_observations
            .clear_rig(&params.rig_id)
            .map_err(|error| command_error(error.to_string()))?;
        if host
            .active
            .as_ref()
            .is_some_and(|active| active.id == params.rig_id)
        {
            if let Err(error) = self.audio.close_rig().map_err(audio_error) {
                let state = host.state()?;
                self.emit_rig_state(&state);
                return Err(error);
            }
            host.active = None;
        }
        let deleted = host
            .store
            .delete(&params.rig_id)
            .map_err(|error| command_error(format!("rig could not be deleted: {error}")));
        let state = host.state()?;
        self.emit_rig_state(&state);
        deleted?;
        Ok(ControlOutput::RigState(state))
    }

    pub(super) fn add_rig_effect(
        &self,
        params: RigEffectAddParams,
    ) -> Result<ControlOutput, ProtocolError> {
        let RigEffectAddParams {
            rig_id,
            plugin_path,
            plugin_id,
            native,
        } = params;
        if let Some(native) = native {
            if plugin_path.is_some() || plugin_id.is_some() {
                return Err(invalid_rig_request(
                    "select exactly one of native, pluginPath, or pluginId",
                ));
            }
            let (name, effect) = native.into_effect();
            return self.edit_rig(&rig_id, |rig| {
                rig.add_internal_effect(name, effect)
                    .map_err(invalid_rig_request)?;
                Ok(())
            });
        }
        let (name, path, plugin_identifier) = if plugin_id.is_some() {
            riffra_catalog::plugins::selected_plugin(
                &self.data_root,
                plugin_path.as_deref(),
                plugin_id.as_deref(),
                riffra_api::output::PluginRole::Effect,
            )
            .map_err(command_error)?
        } else {
            let path = riffra_catalog::plugins::selected_plugin_path(
                &self.data_root,
                plugin_path.as_deref(),
                None,
                riffra_api::output::PluginRole::Effect,
            )
            .map_err(command_error)?;
            let identifier = riffra_catalog::plugins::catalog::plugin_identifier_if_unique(
                &self.data_root,
                &path.to_string_lossy(),
            );
            (
                riffra_catalog::plugins::display_name(&path),
                path,
                identifier,
            )
        };
        self.edit_rig(&rig_id, |rig| {
            rig.add_effect_with_identifier(
                name,
                path.to_string_lossy().into_owned(),
                plugin_identifier,
            )
            .map_err(invalid_rig_request)?;
            Ok(())
        })
    }

    pub(super) fn remove_rig_effect(
        &self,
        params: RigDeviceParams,
    ) -> Result<ControlOutput, ProtocolError> {
        self.plugin_observations
            .clear_rig_device(&params.rig_id, &params.device_id)
            .map_err(|error| command_error(error.to_string()))?;
        self.edit_rig(&params.rig_id, |rig| {
            rig.remove_effect(&params.device_id)
                .map_err(invalid_rig_request)
        })
    }

    pub(super) fn move_rig_effect(
        &self,
        params: RigEffectReorderParams,
    ) -> Result<ControlOutput, ProtocolError> {
        self.plugin_observations
            .clear_rig(&params.rig_id)
            .map_err(|error| command_error(error.to_string()))?;
        self.edit_rig(&params.rig_id, |rig| {
            rig.reorder_effects(&params.device_ids)
                .map_err(invalid_rig_request)
        })
    }

    pub(super) fn update_rig_effect(
        &self,
        params: RigDeviceBypassParams,
    ) -> Result<ControlOutput, ProtocolError> {
        self.plugin_observations
            .clear_rig_device(&params.rig_id, &params.device_id)
            .map_err(|error| command_error(error.to_string()))?;
        self.edit_rig(&params.rig_id, |rig| {
            rig.set_effect_bypassed(&params.device_id, params.bypassed)
                .map_err(invalid_rig_request)
        })
    }

    pub(super) fn set_rig_internal_effect(
        &self,
        params: riffra_api::params::RigEffectNativeSetParams,
    ) -> Result<ControlOutput, ProtocolError> {
        let riffra_api::params::RigEffectNativeSetParams {
            rig_id,
            device_id,
            effect_type,
            params,
        } = params;
        self.edit_rig(&rig_id, |rig| {
            rig.set_internal_effect(&device_id, effect_type, params.clone())
                .map_err(invalid_rig_request)
        })
    }

    pub(super) fn list_rig_effect_parameters(
        &self,
        params: RigDeviceParams,
    ) -> Result<ControlOutput, ProtocolError> {
        let host = self.lock_rig()?;
        let rig = load_rig(&host, &params.rig_id)?;
        let device = rig
            .effects
            .iter()
            .find(|effect| effect.id == params.device_id)
            .ok_or_else(|| invalid_rig_request("channel effect is not registered"))?;
        let internal = device.as_internal().ok_or_else(|| {
            invalid_rig_request("rig.effect.parameter.list targets a native effect")
        })?;
        Ok(ControlOutput::DeviceParameters(
            crate::dispatcher::internal_effect_parameters(internal),
        ))
    }

    pub(super) fn start_rig(
        &self,
        params: riffra_api::params::RigIdParams,
    ) -> Result<ControlOutput, ProtocolError> {
        if self.safe_mode {
            return Err(ProtocolError::new(
                ErrorCode::RuntimeUnavailable,
                "Safe Mode blocks live rig audio",
            ));
        }
        let mut host = self.lock_rig()?;
        let rig = load_rig(&host, &params.rig_id)?;
        let rig = self.apply_rig_projection(&mut host, rig)?;
        // The rig already plays; losing the record only loses the bar's next suggestion.
        if let Err(error) = host.store.record_played(&rig.id) {
            tracing::warn!(rig_id = %rig.id, %error, "the rig played last could not be recorded");
        }
        let state = host.state()?;
        self.emit_rig_state(&state);
        Ok(ControlOutput::RigState(state))
    }

    pub(super) fn stop_rig(&self) -> Result<ControlOutput, ProtocolError> {
        let mut host = self.lock_rig()?;
        if let Some(active) = &host.active {
            let rig_id = active.id.clone();
            self.audio.close_rig().map_err(audio_error)?;
            self.plugin_observations
                .clear_rig(&rig_id)
                .map_err(|error| command_error(error.to_string()))?;
            host.active = None;
        }
        let state = host.state()?;
        self.emit_rig_state(&state);
        Ok(ControlOutput::RigState(state))
    }

    pub(super) fn open_rig_editor(
        &self,
        params: RigEditorOpenParams,
    ) -> Result<ControlOutput, ProtocolError> {
        if self.safe_mode {
            return Err(ProtocolError::new(
                ErrorCode::RuntimeUnavailable,
                "Safe Mode blocks VST3 loading",
            ));
        }
        let host = self.lock_rig()?;
        if !host
            .active
            .as_ref()
            .is_some_and(|active| active.id == params.rig_id)
        {
            return Err(invalid_rig_request("the rig is not playing"));
        }
        let rig = load_rig(&host, &params.rig_id)?;
        let device = rig
            .effects
            .iter()
            .find(|device| device.id == params.device_id)
            .ok_or_else(|| invalid_rig_request("rig effect is not registered"))?;
        let plugin = device
            .as_vst3()
            .ok_or_else(|| invalid_rig_request("native effects do not provide a plugin editor"))?;
        if device.bypassed || plugin.disabled_placeholder {
            return Err(invalid_rig_request("a bypassed rig effect has no editor"));
        }
        self.audio
            .ephemeral()
            .open_rig_editor(&params.device_id, params.window_anchor)
            .map_err(audio_error)?;
        Ok(ControlOutput::Ok(()))
    }

    /// Re-opens the playing rig after an audio environment change or sidecar
    /// restart. A rig that can no longer be prepared stops being reported as
    /// playing.
    pub(super) fn reopen_active_rig(&self) -> Result<(), String> {
        let mut host = self
            .rig
            .lock()
            .map_err(|_| "rig lock was poisoned".to_owned())?;
        let Some(active_id) = host.active.as_ref().map(|active| active.id.clone()) else {
            return Ok(());
        };
        // The audio environment changed, so the sidecar rebuilds the prepared
        // chain: take the editor's closing snapshot first.
        if let Err(error) = self.settle_rig_editor(&mut host) {
            tracing::warn!(rig_id = %active_id, error = %error.message,
                "rig editor state could not be taken before reopening");
        }
        let rig = match host.store.load(&active_id) {
            Ok(rig) => rig,
            Err(error) => {
                host.active = None;
                tracing::warn!(rig_id = %active_id, %error, "playing rig could not be reloaded");
                if let Ok(state) = host.state() {
                    self.emit_rig_state(&state);
                }
                return Ok(());
            }
        };
        if let Err(error) = self.apply_rig_projection(&mut host, rig) {
            host.active = None;
            tracing::warn!(rig_id = %active_id, error = %error.message, "playing rig could not be restored");
            if let Ok(state) = host.state() {
                self.emit_rig_state(&state);
            }
            return Err(error.message);
        }
        Ok(())
    }
}

fn load_rig(host: &RigHost, rig_id: &str) -> Result<Rig, ProtocolError> {
    host.store.load(rig_id).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            invalid_rig_request("rig is not registered")
        } else {
            command_error(format!("rig could not be loaded: {error}"))
        }
    })
}

fn save_rig(store: &RigStore, rig: &Rig) -> Result<(), ProtocolError> {
    store
        .save(rig)
        .map_err(|error| command_error(format!("rig could not be saved: {error}")))
}

fn invalid_rig_request(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::InvalidRequest, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::params::{RigCreateParams, RigUpdateParams};

    fn host(label: &str, safe_mode: bool) -> (std::path::PathBuf, Arc<HostState>) {
        let root = std::env::temp_dir().join(format!(
            "riffra-rig-host-{label}-{}",
            riffra_core::new_instance_id()
        ));
        let state = HostState::for_test(
            &root,
            riffra_core::CreativeSession::new(0),
            riffra_engine::AudioSupervisor::offline("test"),
            safe_mode,
        );
        (root, state)
    }

    fn created(state: &HostState, name: &str) -> RigState {
        match state
            .create_rig(RigCreateParams {
                name: name.into(),
                channel_index: 1,
            })
            .unwrap()
        {
            ControlOutput::RigState(state) => state,
            output => panic!("unexpected create output: {output:?}"),
        }
    }

    #[test]
    fn rig_commands_edit_and_persist_the_host_owned_list() {
        // Arrange
        let (root, state) = host("commands", false);
        let first = created(&state, "First");
        let first_id = first.rigs[0].id.clone();
        let store = RigStore::new(&root);

        // Act
        let updated = match state
            .update_rig(RigUpdateParams {
                rig_id: first_id.clone(),
                name: Some("Live".into()),
                channel_index: Some(2),
                gain_db: Some(-6.0),
            })
            .unwrap()
        {
            ControlOutput::RigState(state) => state,
            output => panic!("unexpected update output: {output:?}"),
        };
        let with_effect = state
            .add_rig_effect(RigEffectAddParams {
                native: None,
                rig_id: first_id.clone(),
                plugin_path: Some("C:/Plugins/Delay.vst3".into()),
                plugin_id: None,
            })
            .unwrap();
        let ControlOutput::RigState(with_effect) = with_effect else {
            panic!("unexpected effect output");
        };
        let duplicated = state
            .duplicate_rig(riffra_api::params::RigIdParams {
                rig_id: first_id.clone(),
            })
            .unwrap();
        let ControlOutput::RigState(duplicated) = duplicated else {
            panic!("unexpected duplicate output");
        };
        let with_native = state
            .add_rig_effect(RigEffectAddParams {
                native: Some(riffra_api::params::NativeEffectAddSpec {
                    effect_type: riffra_core::InternalEffectType::Compressor(
                        riffra_core::CompressorMode::Clean,
                    ),
                    name: None,
                    params: None,
                }),
                rig_id: first_id.clone(),
                plugin_path: None,
                plugin_id: None,
            })
            .unwrap();
        let ControlOutput::RigState(with_native) = with_native else {
            panic!("unexpected native effect output");
        };
        let device_id = with_effect.rigs[0].effects[0].id.clone();

        // Assert
        assert_eq!(updated.rigs[0].name, "Live");
        assert_eq!(updated.rigs[0].audio_input.channel_index, 2);
        assert_eq!(updated.rigs[0].gain_db, -6.0);
        assert_eq!(store.load(&first_id).unwrap().effects[0].id, device_id);
        assert_eq!(with_native.rigs[0].effects[1].name, "Compressor");
        assert!(with_native.rigs[0].effects[1].as_internal().is_some());
        assert_eq!(duplicated.rigs.len(), 2);
        assert_ne!(duplicated.rigs[1].id, first_id);

        // Act / Assert: a second start/stop without a sidecar is rejected, and
        // a stopped rig stays stopped.
        assert!(
            state
                .start_rig(riffra_api::params::RigIdParams {
                    rig_id: first_id.clone(),
                })
                .is_err()
        );
        let ControlOutput::RigState(stopped) = state.stop_rig().unwrap() else {
            panic!("unexpected stop output");
        };
        assert_eq!(stopped.active_rig_id, None);
        assert_eq!(stopped.last_played_rig_id, None);
        store.record_played(&first_id).unwrap();
        let ControlOutput::RigState(recorded) = state.stop_rig().unwrap() else {
            panic!("unexpected stop output");
        };
        assert_eq!(
            recorded.last_played_rig_id.as_deref(),
            Some(first_id.as_str())
        );

        // Act
        let remaining = state
            .delete_rig(riffra_api::params::RigIdParams { rig_id: first_id })
            .unwrap();

        // Assert
        let ControlOutput::RigState(remaining) = remaining else {
            panic!("unexpected delete output");
        };
        assert_eq!(remaining.rigs.len(), 1);
        assert_eq!(remaining.last_played_rig_id, None);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn safe_mode_rejects_starting_a_rig() {
        // Arrange
        let (root, state) = host("safe-mode", true);
        let state_with_rig = created(&state, "Live");

        // Act
        let error = state
            .start_rig(riffra_api::params::RigIdParams {
                rig_id: state_with_rig.rigs[0].id.clone(),
            })
            .unwrap_err();

        // Assert
        assert_eq!(error.code, ErrorCode::RuntimeUnavailable);
        assert_eq!(state.rig_state().unwrap().active_rig_id, None);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    fn rig_observation(
        rig_id: &str,
        device_id: &riffra_core::DeviceId,
        parameter_values: Vec<f32>,
        state_data: Option<String>,
        projection_revision: u64,
        edit_token: u64,
        is_final: bool,
    ) -> riffra_engine::PluginStateObserved {
        riffra_engine::PluginStateObserved {
            target: riffra_engine::PluginObservationTarget::Rig {
                rig_id: rig_id.to_owned(),
                device_id: device_id.clone(),
            },
            projection_revision,
            edit_token,
            state: riffra_engine::RuntimePluginState {
                parameter_values,
                state_data,
                program_index: None,
                bypassed: false,
            },
            is_final,
            source_plugin_path: None,
        }
    }

    #[test]
    fn editor_state_is_saved_only_for_the_playing_projection_revision() {
        // Arrange
        let (root, state) = host("editor", false);
        let created = created(&state, "Live");
        let rig_id = created.rigs[0].id.clone();
        let with_effect = state
            .add_rig_effect(RigEffectAddParams {
                native: None,
                rig_id: rig_id.clone(),
                plugin_path: Some("C:/Plugins/Delay.vst3".into()),
                plugin_id: None,
            })
            .unwrap();
        let ControlOutput::RigState(with_effect) = with_effect else {
            panic!("unexpected effect output");
        };
        let device_id = with_effect.rigs[0].effects[0].id.clone();
        let revision = state.rig.lock().unwrap().revision;
        state.rig.lock().unwrap().active = Some(ActiveRig {
            id: rig_id.clone(),
            revision,
            effects: Vec::new(),
        });
        let store = RigStore::new(&root);

        // Act
        state
            .try_apply_rig_plugin_change(&rig_observation(
                &rig_id,
                &device_id,
                vec![0.25],
                Some("state".into()),
                revision,
                1,
                false,
            ))
            .unwrap();
        state
            .try_apply_rig_plugin_change(&rig_observation(
                &rig_id,
                &device_id,
                vec![0.75],
                None,
                9,
                2,
                false,
            ))
            .unwrap();
        // The closing snapshot may reach persistence after the Host cleared
        // the active rig; it still belongs to the last projection revision.
        state.rig.lock().unwrap().active = None;
        state
            .try_apply_rig_plugin_change(&rig_observation(
                &rig_id,
                &device_id.clone(),
                vec![0.5],
                None,
                revision,
                3,
                true,
            ))
            .unwrap();

        // Assert
        let device = &store
            .load(&created.rigs[0].id)
            .unwrap()
            .effects
            .into_iter()
            .find(|effect| effect.id == device_id)
            .unwrap();
        let plugin = device.as_vst3().unwrap();
        assert_eq!(plugin.parameter_values, [0.5]);
        assert_eq!(plugin.state_data.as_deref(), None);

        // Native rig effects list parameters from the catalog and persist physical updates.
        let added_native = state
            .add_rig_effect(RigEffectAddParams {
                rig_id: created.rigs[0].id.clone(),
                plugin_path: None,
                plugin_id: None,
                native: Some(riffra_api::params::NativeEffectAddSpec {
                    effect_type: riffra_core::InternalEffectType::Utility,
                    name: None,
                    params: None,
                }),
            })
            .unwrap();
        let ControlOutput::RigState(added_native) = added_native else {
            panic!("unexpected rig output");
        };
        let native_id = added_native.rigs[0]
            .effects
            .iter()
            .find(|effect| effect.as_internal().is_some())
            .unwrap()
            .id
            .clone();
        let listed = state
            .list_rig_effect_parameters(RigDeviceParams {
                rig_id: created.rigs[0].id.clone(),
                device_id: native_id.clone(),
            })
            .unwrap();
        let ControlOutput::DeviceParameters(parameters) = listed else {
            panic!("unexpected parameter output");
        };
        assert_eq!(parameters.len(), 7);
        state
            .set_rig_internal_effect(riffra_api::params::RigEffectNativeSetParams {
                rig_id: created.rigs[0].id.clone(),
                device_id: native_id.clone(),
                effect_type: None,
                params: std::collections::BTreeMap::from([(
                    "output_db".into(),
                    riffra_core::InternalParamValue::Number(-6.0),
                )]),
            })
            .unwrap();
        let saved_native = store
            .load(&created.rigs[0].id)
            .unwrap()
            .effects
            .into_iter()
            .find(|effect| effect.id == native_id)
            .unwrap();
        assert_eq!(
            saved_native.as_internal().unwrap().params["output_db"],
            riffra_core::InternalParamValue::Number(-6.0)
        );
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }
}
