//! Volatile plugin-edit observation state shared by projection and persistence.
//!
//! These maps belong to the running native Audio Runtime generation. They are
//! never persisted with the Project and are discarded when the sidecar
//! generation changes or the active Project is replaced.

use riffra_core::{CreativeSession, DeviceId, EffectOwner, Vst3Plugin};
use riffra_engine::RuntimePluginState;
use riffra_engine::execution::{
    GraphEffectDevice, GraphInstrument, GraphMixer, ProjectedTimeline, RigProjection,
};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

#[derive(Debug, thiserror::Error)]
#[error("plugin observations lock was poisoned")]
pub(crate) struct PluginObservationError;

#[derive(Default)]
struct ObservationState {
    generation: u64,
    timeline_tokens: HashMap<(EffectOwner, DeviceId), u64>,
    timeline_floors: HashMap<(EffectOwner, DeviceId), u64>,
    rig_tokens: HashMap<(String, DeviceId), u64>,
}

/// Tracks acknowledged native edit tokens and observation staleness floors.
#[derive(Default)]
pub(crate) struct PluginObservations {
    state: Mutex<ObservationState>,
}

fn synchronize_generation(state: &mut ObservationState, generation: u64) {
    if state.generation == generation {
        return;
    }
    state.generation = generation;
    state.timeline_tokens.clear();
    state.timeline_floors.clear();
    state.rig_tokens.clear();
}

impl PluginObservations {
    fn lock(&self) -> Result<MutexGuard<'_, ObservationState>, PluginObservationError> {
        self.state.lock().map_err(|_| PluginObservationError)
    }

    fn lock_at_generation(
        &self,
        generation: u64,
    ) -> Result<MutexGuard<'_, ObservationState>, PluginObservationError> {
        let mut state = self.lock()?;
        synchronize_generation(&mut state, generation);
        Ok(state)
    }

    pub(crate) fn record_timeline_token(
        &self,
        owner: EffectOwner,
        device_id: DeviceId,
        edit_token: u64,
        generation: u64,
    ) -> Result<(), PluginObservationError> {
        self.lock_at_generation(generation)?
            .timeline_tokens
            .insert((owner, device_id), edit_token);
        Ok(())
    }

    pub(crate) fn clear_timeline_devices(
        &self,
        devices: &[(EffectOwner, DeviceId)],
        invalidated_revision: u64,
        generation: u64,
    ) -> Result<(), PluginObservationError> {
        let mut state = self.lock_at_generation(generation)?;
        for key in devices {
            state.timeline_tokens.remove(key);
            let floor = state.timeline_floors.entry(key.clone()).or_default();
            *floor = (*floor).max(invalidated_revision);
        }
        Ok(())
    }

    pub(crate) fn reset_timeline(&self, generation: u64) -> Result<(), PluginObservationError> {
        let mut state = self.lock_at_generation(generation)?;
        state.timeline_tokens.clear();
        state.timeline_floors.clear();
        Ok(())
    }

    pub(crate) fn timeline_observation_stale(
        &self,
        owner: &EffectOwner,
        device_id: &DeviceId,
        projection_revision: u64,
        generation: u64,
    ) -> Result<bool, PluginObservationError> {
        let state = self.lock_at_generation(generation)?;
        let floor = state
            .timeline_floors
            .get(&(owner.clone(), device_id.clone()))
            .copied()
            .unwrap_or(0);
        Ok(projection_revision < floor)
    }

    pub(crate) fn inject_timeline_tokens(
        &self,
        projection: &mut ProjectedTimeline,
        generation: u64,
    ) -> Result<(), PluginObservationError> {
        let state = self.lock_at_generation(generation)?;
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
        Ok(())
    }

    pub(crate) fn record_rig_token(
        &self,
        rig_id: &str,
        device_id: DeviceId,
        edit_token: u64,
        generation: u64,
    ) -> Result<(), PluginObservationError> {
        self.lock_at_generation(generation)?
            .rig_tokens
            .insert((rig_id.to_owned(), device_id), edit_token);
        Ok(())
    }

    pub(crate) fn clear_rig_device(
        &self,
        rig_id: &str,
        device_id: &DeviceId,
        generation: u64,
    ) -> Result<(), PluginObservationError> {
        self.lock_at_generation(generation)?
            .rig_tokens
            .remove(&(rig_id.to_owned(), device_id.clone()));
        Ok(())
    }

    pub(crate) fn clear_rig(
        &self,
        rig_id: &str,
        generation: u64,
    ) -> Result<(), PluginObservationError> {
        self.lock_at_generation(generation)?
            .rig_tokens
            .retain(|(id, _), _| id != rig_id);
        Ok(())
    }

    pub(crate) fn inject_rig_tokens(
        &self,
        projection: &mut RigProjection,
        generation: u64,
    ) -> Result<(), PluginObservationError> {
        let state = self.lock_at_generation(generation)?;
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
        Ok(())
    }
}

/// Returns whether the canonical plugin already matches a runtime snapshot.
pub(crate) fn plugin_state_matches(plugin: &Vst3Plugin, state: &RuntimePluginState) -> bool {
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

/// Lists the VST3 devices whose plugin state or bypass differs between two
/// revisions.
pub(crate) fn changed_timeline_devices(
    before: &CreativeSession,
    after: &CreativeSession,
) -> Vec<(EffectOwner, DeviceId)> {
    let before = plugin_devices(before);
    let after = plugin_devices(after);
    let mut changed = Vec::new();
    for (key, after_state) in &after {
        if before.get(key) != Some(after_state) {
            changed.push(key.clone());
        }
    }
    for key in before.keys() {
        if !after.contains_key(key) {
            changed.push(key.clone());
        }
    }
    changed
}

fn plugin_devices(
    session: &CreativeSession,
) -> HashMap<(EffectOwner, DeviceId), (&Vst3Plugin, bool)> {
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
                (plugin, instrument.bypassed),
            );
        }
        for effect in &track.effects {
            if let Some(plugin) = effect.as_vst3() {
                states.insert(
                    (owner.clone(), effect.id.clone()),
                    (plugin, effect.bypassed),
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
                    (plugin, effect.bypassed),
                );
            }
        }
    }
    for effect in &session.arrangement.mixer.master_effects {
        if let Some(plugin) = effect.as_vst3() {
            states.insert(
                (EffectOwner::Master, effect.id.clone()),
                (plugin, effect.bypassed),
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
        let device_id: DeviceId = "device:1".to_owned().try_into().unwrap();

        // Act
        observations
            .record_timeline_token(EffectOwner::Master, device_id.clone(), 9, 1)
            .unwrap();
        let mut projection = timeline_projection(&device_id);
        observations
            .inject_timeline_tokens(&mut projection, 1)
            .unwrap();

        // Assert
        assert_eq!(
            token_of(&projection.snapshot.graph.mixer.master_effects[0]),
            Some(9)
        );
        observations
            .clear_timeline_devices(&[(EffectOwner::Master, device_id.clone())], 5, 1)
            .unwrap();
        assert!(
            observations
                .timeline_observation_stale(&EffectOwner::Master, &device_id, 4, 1)
                .unwrap()
        );
        assert!(
            !observations
                .timeline_observation_stale(&EffectOwner::Master, &device_id, 5, 1)
                .unwrap()
        );
        let mut projection = timeline_projection(&device_id);
        observations
            .inject_timeline_tokens(&mut projection, 1)
            .unwrap();
        assert_eq!(
            token_of(&projection.snapshot.graph.mixer.master_effects[0]),
            None
        );
        observations
            .record_timeline_token(EffectOwner::Master, device_id.clone(), 11, 1)
            .unwrap();
        let mut projection = timeline_projection(&device_id);
        observations
            .inject_timeline_tokens(&mut projection, 2)
            .unwrap();
        assert_eq!(
            token_of(&projection.snapshot.graph.mixer.master_effects[0]),
            None
        );
    }

    #[test]
    fn changed_devices_compare_vst3_state_and_bypass_directly() {
        // Arrange
        let mut session = CreativeSession::new(1);
        let mut track = riffra_core::Track::audio("track:1".try_into().unwrap(), "Track".into());
        let mut effect = riffra_core::EffectDevice::new(
            "device:1".try_into().unwrap(),
            "Effect".into(),
            "fx.vst3".into(),
        )
        .unwrap();
        effect.as_vst3_mut().unwrap().parameter_values = vec![0.25];
        track.effects.push(effect);
        session.arrangement.tracks.push(track);
        let mut renamed = session.clone();
        renamed.arrangement.tracks[0].name = "Renamed".into();
        let mut parameter_changed = session.clone();
        parameter_changed.arrangement.tracks[0].effects[0]
            .as_vst3_mut()
            .unwrap()
            .parameter_values = vec![0.5];
        let mut bypassed = session.clone();
        bypassed.arrangement.tracks[0].effects[0].bypassed = true;

        // Act
        let renamed_changes = changed_timeline_devices(&session, &renamed);
        let parameter_changes = changed_timeline_devices(&session, &parameter_changed);
        let bypass_changes = changed_timeline_devices(&session, &bypassed);

        // Assert
        assert!(renamed_changes.is_empty());
        assert_eq!(
            parameter_changes,
            [(
                EffectOwner::Track {
                    id: "track:1".try_into().unwrap()
                },
                "device:1".try_into().unwrap()
            )]
        );
        assert_eq!(
            bypass_changes,
            [(
                EffectOwner::Track {
                    id: "track:1".try_into().unwrap()
                },
                "device:1".try_into().unwrap()
            )]
        );
    }

    #[test]
    fn rig_tokens_are_injected_and_discarded_on_generation_change() {
        // Arrange
        let observations = PluginObservations::default();
        let device_id: DeviceId = "device:1".to_owned().try_into().unwrap();
        let mut projection = RigProjection {
            rig_id: "rig:1".into(),
            revision: 2,
            audio_input_channel: 0,
            gain_db: 0.0,
            effects: vec![effect(&device_id)],
        };

        // Act
        observations
            .record_rig_token("rig:1", device_id.clone(), 4, 1)
            .unwrap();
        observations.inject_rig_tokens(&mut projection, 1).unwrap();

        // Assert
        assert_eq!(token_of(&projection.effects[0]), Some(4));
        observations.inject_rig_tokens(&mut projection, 2).unwrap();
        assert_eq!(token_of(&projection.effects[0]), None);
    }
}
