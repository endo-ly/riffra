//! Volatile plugin-edit observation state shared by projection and persistence.
//!
//! These maps belong to the running native Audio Runtime generation. They are
//! never persisted with the Project and are discarded when the sidecar
//! generation changes or the active Project is replaced.

use super::HostState;
use riffra_core::{CreativeSession, DeviceId, EffectOwner, WorkState};
use riffra_engine::execution::{
    GraphEffectDevice, GraphInstrument, GraphMixer, ProjectedTimeline, RigProjection,
    project_session,
};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
struct ObservationState {
    generation: u64,
    timeline_tokens: HashMap<(EffectOwner, DeviceId), u64>,
    timeline_floors: HashMap<(EffectOwner, DeviceId), u64>,
    rig_tokens: HashMap<(String, DeviceId), u64>,
}

impl HostState {
    pub(crate) fn runtime_generation(&self) -> u64 {
        self.audio.query().runtime_generation()
    }

    pub(crate) fn sync_plugin_observations(&self) {
        self.plugin_observations
            .sync_generation(self.runtime_generation());
    }

    pub(crate) fn project_live_session(
        &self,
        project_id: &str,
        session: &CreativeSession,
        work: &WorkState,
    ) -> Result<ProjectedTimeline, String> {
        let mut projection = project_session(
            &self.library_db,
            self.built_in_instruments.as_ref(),
            project_id,
            session,
            work,
            &self.audio.query().quarantined_plugin_paths(),
        )?;
        self.plugin_observations
            .inject_timeline_tokens(&mut projection, self.runtime_generation());
        Ok(projection)
    }
}

/// Tracks acknowledged native edit tokens and observation staleness floors.
#[derive(Default)]
pub(crate) struct PluginObservations {
    state: Mutex<ObservationState>,
}

impl PluginObservations {
    fn lock(&self) -> std::sync::MutexGuard<'_, ObservationState> {
        self.state
            .lock()
            .expect("plugin observations lock was poisoned")
    }

    pub(crate) fn sync_generation(&self, generation: u64) {
        let mut state = self.lock();
        if state.generation == generation {
            return;
        }
        state.generation = generation;
        state.timeline_tokens.clear();
        state.timeline_floors.clear();
        state.rig_tokens.clear();
    }

    pub(crate) fn record_timeline_token(
        &self,
        owner: EffectOwner,
        device_id: DeviceId,
        edit_token: u64,
    ) {
        self.lock()
            .timeline_tokens
            .insert((owner, device_id), edit_token);
    }

    pub(crate) fn clear_timeline_device(
        &self,
        owner: EffectOwner,
        device_id: DeviceId,
        invalidated_revision: u64,
    ) {
        let mut state = self.lock();
        let key = (owner, device_id);
        state.timeline_tokens.remove(&key);
        let floor = state.timeline_floors.entry(key).or_default();
        *floor = (*floor).max(invalidated_revision);
    }

    pub(crate) fn reset_timeline(&self) {
        let mut state = self.lock();
        state.timeline_tokens.clear();
        state.timeline_floors.clear();
    }

    pub(crate) fn timeline_observation_stale(
        &self,
        owner: &EffectOwner,
        device_id: &DeviceId,
        projection_revision: u64,
    ) -> bool {
        let state = self.lock();
        let floor = state
            .timeline_floors
            .get(&(owner.clone(), device_id.clone()))
            .copied()
            .unwrap_or(0);
        projection_revision < floor
    }

    pub(crate) fn inject_timeline_tokens(
        &self,
        projection: &mut ProjectedTimeline,
        generation: u64,
    ) {
        self.sync_generation(generation);
        let state = self.lock();
        let graph = &mut projection.snapshot.graph;
        for track in &mut graph.tracks {
            let owner = EffectOwner::Track {
                id: track.id.clone(),
            };
            inject_effects(&mut track.effects, &state.timeline_tokens, |device_id| {
                (owner.clone(), device_id.clone())
            });
            if let Some(GraphInstrument::Vst3 {
                id, state: plugin, ..
            }) = &mut track.instrument
            {
                plugin.acknowledged_edit_token = state
                    .timeline_tokens
                    .get(&(owner.clone(), id.clone()))
                    .copied();
            }
        }
        inject_mixer_tokens(&mut graph.mixer, &state.timeline_tokens);
    }

    pub(crate) fn record_rig_token(&self, rig_id: &str, device_id: DeviceId, edit_token: u64) {
        self.lock()
            .rig_tokens
            .insert((rig_id.to_owned(), device_id), edit_token);
    }

    pub(crate) fn clear_rig_device(&self, rig_id: &str, device_id: &DeviceId) {
        self.lock()
            .rig_tokens
            .remove(&(rig_id.to_owned(), device_id.clone()));
    }

    pub(crate) fn clear_rig(&self, rig_id: &str) {
        self.lock().rig_tokens.retain(|(id, _), _| id != rig_id);
    }

    pub(crate) fn clear_changed_timeline_devices(
        &self,
        before: &CreativeSession,
        after: &CreativeSession,
        revision: u64,
    ) -> bool {
        let before = device_states(before);
        let after = device_states(after);
        let mut changed = false;
        let mut state = self.lock();
        for (key, after_state) in &after {
            if before.get(key) != Some(after_state) {
                state.timeline_tokens.remove(key);
                let floor = state.timeline_floors.entry(key.clone()).or_default();
                *floor = (*floor).max(revision);
                changed = true;
            }
        }
        for key in before.keys() {
            if !after.contains_key(key) {
                state.timeline_tokens.remove(key);
                let floor = state.timeline_floors.entry(key.clone()).or_default();
                *floor = (*floor).max(revision);
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn inject_rig_tokens(&self, projection: &mut RigProjection, generation: u64) {
        self.sync_generation(generation);
        let state = self.lock();
        for device in &mut projection.effects {
            if let GraphEffectDevice::Vst3 {
                id, state: plugin, ..
            } = device
            {
                plugin.acknowledged_edit_token = state
                    .rig_tokens
                    .get(&(projection.rig_id.clone(), id.clone()))
                    .copied();
            }
        }
    }
}

#[derive(PartialEq)]
struct DeviceState {
    path: String,
    plugin_identifier: Option<String>,
    state_data: Option<String>,
    parameter_values: Vec<f32>,
    program_index: Option<u32>,
    bypassed: bool,
}

fn plugin_device_state(plugin: &riffra_core::Vst3Plugin, bypassed: bool) -> DeviceState {
    DeviceState {
        path: plugin.path.clone(),
        plugin_identifier: plugin.plugin_identifier.clone(),
        state_data: plugin.state_data.as_deref().map(str::to_owned),
        parameter_values: plugin.parameter_values.clone(),
        program_index: plugin.program_index,
        bypassed,
    }
}

fn device_states(session: &CreativeSession) -> HashMap<(EffectOwner, DeviceId), DeviceState> {
    let mut states = HashMap::new();
    for track in &session.arrangement.tracks {
        let owner = EffectOwner::Track {
            id: track.id.clone(),
        };
        if let Some(instrument) = &track.instrument
            && let Some(plugin) = instrument.as_vst3()
        {
            states.insert(
                (owner.clone(), instrument.id.clone()),
                plugin_device_state(plugin, instrument.bypassed),
            );
        }
        for effect in &track.effects {
            if let Some(plugin) = effect.as_vst3() {
                states.insert(
                    (owner.clone(), effect.id.clone()),
                    plugin_device_state(plugin, effect.bypassed),
                );
            }
        }
    }
    for bus in &session.arrangement.mixer.buses {
        let owner = EffectOwner::Bus { id: bus.id.clone() };
        for effect in &bus.effects {
            if let Some(plugin) = effect.as_vst3() {
                states.insert(
                    (owner.clone(), effect.id.clone()),
                    plugin_device_state(plugin, effect.bypassed),
                );
            }
        }
    }
    for effect in &session.arrangement.mixer.master_effects {
        if let Some(plugin) = effect.as_vst3() {
            states.insert(
                (EffectOwner::Master, effect.id.clone()),
                plugin_device_state(plugin, effect.bypassed),
            );
        }
    }
    states
}

fn inject_mixer_tokens(mixer: &mut GraphMixer, tokens: &HashMap<(EffectOwner, DeviceId), u64>) {
    inject_effects(&mut mixer.master_effects, tokens, |device_id| {
        (EffectOwner::Master, device_id.clone())
    });
    for bus in &mut mixer.buses {
        let owner = EffectOwner::Bus { id: bus.id.clone() };
        inject_effects(&mut bus.effects, tokens, |device_id| {
            (owner.clone(), device_id.clone())
        });
    }
}

fn inject_effects(
    effects: &mut [GraphEffectDevice],
    tokens: &HashMap<(EffectOwner, DeviceId), u64>,
    key: impl Fn(&DeviceId) -> (EffectOwner, DeviceId),
) {
    for device in effects {
        if let GraphEffectDevice::Vst3 { id, state, .. } = device {
            state.acknowledged_edit_token = tokens.get(&key(id)).copied();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::MetronomeSound;
    use riffra_engine::execution::{
        ExecutionGraph, GraphEffectDevice, GraphLoopRange, GraphMixdown, GraphMixer,
        GraphPluginState, GraphTimebase, TimelineSnapshot,
    };

    fn effect(id: &DeviceId) -> GraphEffectDevice {
        GraphEffectDevice::Vst3 {
            id: id.clone(),
            path: "fx.vst3".into(),
            plugin_identifier: None,
            state: GraphPluginState {
                state_file_path: None,
                parameter_values: Vec::new(),
                program_index: None,
                bypassed: false,
                acknowledged_edit_token: None,
            },
        }
    }

    fn token_of(device: &GraphEffectDevice) -> Option<u64> {
        match device {
            GraphEffectDevice::Vst3 { state, .. } => state.acknowledged_edit_token,
            GraphEffectDevice::Internal { .. } => None,
        }
    }

    fn timeline_projection(device_id: &DeviceId) -> ProjectedTimeline {
        let timebase = GraphTimebase {
            ppq: 960,
            tempo_changes: vec![riffra_core::TempoChange {
                tick: 0,
                bpm: 120.0,
            }],
            time_signature_changes: vec![riffra_core::TimeSignatureChange {
                tick: 0,
                numerator: 4,
                denominator: 4,
            }],
        };
        ProjectedTimeline {
            snapshot: TimelineSnapshot {
                project_id: "project:test".into(),
                revision: 1,
                graph: ExecutionGraph {
                    mixdown: GraphMixdown::default(),
                    timebase,
                    loop_range: GraphLoopRange {
                        enabled: false,
                        start_tick: 0,
                        end_tick: 0,
                    },
                    punch_range: None,
                    metronome_enabled: false,
                    metronome_sound: MetronomeSound::Beep,
                    master_gain_db: 0.0,
                    tracks: Vec::new(),
                    mixer: GraphMixer {
                        master_effects: vec![effect(device_id)],
                        buses: Vec::new(),
                        sends: Vec::new(),
                        sidechain_sends: Vec::new(),
                    },
                    automation: Vec::new(),
                },
            },
            diagnostics: Default::default(),
        }
    }

    #[test]
    fn timeline_tokens_are_injected_cleared_and_discarded_on_generation_change() {
        // Arrange
        let observations = PluginObservations::default();
        observations.sync_generation(1);
        let device_id: DeviceId = "device:1".to_owned().try_into().unwrap();

        // Act
        observations.record_timeline_token(EffectOwner::Master, device_id.clone(), 9);
        let mut projection = timeline_projection(&device_id);
        observations.inject_timeline_tokens(&mut projection, 1);

        // Assert
        assert_eq!(
            token_of(&projection.snapshot.graph.mixer.master_effects[0]),
            Some(9)
        );
        observations.clear_timeline_device(EffectOwner::Master, device_id.clone(), 5);
        assert!(observations.timeline_observation_stale(&EffectOwner::Master, &device_id, 4));
        assert!(!observations.timeline_observation_stale(&EffectOwner::Master, &device_id, 5));
        let mut projection = timeline_projection(&device_id);
        observations.inject_timeline_tokens(&mut projection, 1);
        assert_eq!(
            token_of(&projection.snapshot.graph.mixer.master_effects[0]),
            None
        );
        observations.record_timeline_token(EffectOwner::Master, device_id.clone(), 11);
        observations.sync_generation(2);
        let mut projection = timeline_projection(&device_id);
        observations.inject_timeline_tokens(&mut projection, 2);
        assert_eq!(
            token_of(&projection.snapshot.graph.mixer.master_effects[0]),
            None
        );
    }

    #[test]
    fn rig_tokens_are_injected_and_discarded_on_generation_change() {
        // Arrange
        let observations = PluginObservations::default();
        observations.sync_generation(1);
        let device_id: DeviceId = "device:1".to_owned().try_into().unwrap();
        let mut projection = RigProjection {
            rig_id: "rig:1".into(),
            revision: 2,
            audio_input_channel: 0,
            gain_db: 0.0,
            effects: vec![effect(&device_id)],
        };

        // Act
        observations.record_rig_token("rig:1", device_id.clone(), 4);
        observations.inject_rig_tokens(&mut projection, 1);

        // Assert
        assert_eq!(token_of(&projection.effects[0]), Some(4));
        observations.sync_generation(2);
        observations.inject_rig_tokens(&mut projection, 2);
        assert_eq!(token_of(&projection.effects[0]), None);
    }
}
