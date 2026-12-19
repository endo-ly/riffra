//! Track device, input, and automation application operations.

use super::*;

/// Largest parameter index a VST3 plugin may address.
pub const MAX_PLUGIN_PARAMETERS: usize = 16_384;

impl<'a, S> Application<'a, S>
where
    S: ProjectStorage + ?Sized,
{
    /// Updates the MIDI settings on an assigned Instrument Track device.
    pub fn set_track_instrument_midi(
        &mut self,
        track_id: &TrackId,
        mut settings: crate::InstrumentMidiSettings,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        settings
            .validate_and_normalize()
            .map_err(ApplicationError::InvalidCommand)?;
        self.commit(|session, _work| {
            let track = session
                .arrangement
                .tracks
                .iter_mut()
                .find(|track| track.id == *track_id)
                .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
            if track.kind != TrackKind::Instrument {
                return Err(ApplicationError::InvalidCommand(
                    "only instrument tracks can configure instrument MIDI settings".into(),
                ));
            }
            let instrument = track.instrument.as_mut().ok_or_else(|| {
                ApplicationError::InvalidCommand(
                    "the instrument track has no assigned instrument".into(),
                )
            })?;
            instrument.midi = settings;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Routes or clears a physical audio input on an Audio Track.
    pub fn set_track_audio_input(
        &mut self,
        track_id: &TrackId,
        channel_index: Option<u32>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, work| {
            let track = session
                .arrangement
                .tracks
                .iter()
                .find(|track| track.id == *track_id)
                .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
            if track.kind != TrackKind::Audio {
                return Err(ApplicationError::InvalidCommand(
                    "only audio tracks can route a physical audio input".into(),
                ));
            }
            work.track_mut(track_id).audio_input =
                channel_index.map(|channel_index| AudioInputRoute { channel_index });
            Ok(())
        })
    }

    /// Routes or clears a MIDI input on an Instrument Track.
    pub fn set_track_midi_input(
        &mut self,
        track_id: &TrackId,
        route: MidiInputRoute,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if route
            .channel
            .is_some_and(|channel| !(1..=16).contains(&channel))
        {
            return Err(ApplicationError::InvalidCommand(
                "midi channel must be between 1 and 16".into(),
            ));
        }
        self.commit(|session, work| {
            let track = session
                .arrangement
                .tracks
                .iter()
                .find(|track| track.id == *track_id)
                .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
            if track.kind != TrackKind::Instrument {
                return Err(ApplicationError::InvalidCommand(
                    "only instrument tracks can route MIDI input".into(),
                ));
            }
            work.track_mut(track_id).midi_input = route;
            Ok(())
        })
    }

    /// Assigns or clears an Instrument Track's instrument device.
    pub fn set_track_instrument(
        &mut self,
        track_id: &TrackId,
        instrument: Option<TrackInstrument>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let track = session
                .arrangement
                .tracks
                .iter_mut()
                .find(|track| track.id == *track_id)
                .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
            if track.kind != TrackKind::Instrument {
                return Err(ApplicationError::InvalidCommand(
                    "only instrument tracks can host an instrument".into(),
                ));
            }
            if let Some(previous) = &track.instrument
                && !instrument
                    .as_ref()
                    .is_some_and(|replacement| same_plugin_identity(previous, replacement))
            {
                let previous_id = &previous.id;
                remove_device_automation(&mut session.arrangement.automation_lanes, previous_id);
            }
            track.instrument = instrument;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Builds an Instrument Track assignment for host runtime validation
    /// without changing canonical state.
    ///
    /// # Errors
    /// Returns an error when the Track or plugin descriptor is invalid.
    pub fn prepare_track_instrument(
        &self,
        track_id: &TrackId,
        instrument: TrackInstrument,
    ) -> Result<crate::PreparedSession, ApplicationError> {
        PreparedSession::from_snapshot(&self.core.snapshot(), |session, _work| {
            let track = session
                .arrangement
                .tracks
                .iter_mut()
                .find(|track| track.id == *track_id)
                .ok_or_else(|| crate::DomainError::UnknownTrack(track_id.to_string()))?;
            if track.kind != TrackKind::Instrument {
                return Err(ApplicationError::InvalidCommand(
                    "only instrument tracks can host an instrument".into(),
                ));
            }
            if let Some(previous) = &track.instrument
                && !same_plugin_identity(previous, &instrument)
            {
                let previous_id = &previous.id;
                remove_device_automation(&mut session.arrangement.automation_lanes, previous_id);
            }
            track.instrument = Some(instrument);
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Adds an effect device and returns its Core-allocated identity.
    ///
    /// The device identity is allocated from a UUID-based namespace so it is
    /// independent of the canonical commit sequence and remains unique across
    /// process restarts and candidate sessions.
    ///
    /// # Errors
    /// Returns an error for an unknown owner, invalid plugin, or failed save.
    pub fn add_effect_with_created_ids(
        &mut self,
        owner: &crate::EffectOwner,
        name: String,
        path: String,
        plugin_identifier: Option<String>,
    ) -> Result<super::ApplicationMutation, ApplicationError> {
        let device_id: DeviceId = next_typed_id("device:effect");
        let device =
            EffectDevice::new_with_identifier(device_id.clone(), name, path, plugin_identifier)
                .map_err(ApplicationError::InvalidCommand)?;
        let session = self.commit(|session, _work| {
            let effects = session.arrangement.effects_mut(owner)?;
            crate::domain::plugin::push_effect(effects, device)
                .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })?;
        Ok(super::ApplicationMutation::one(
            session,
            CreatedEntityKind::Devices,
            device_id.to_string(),
        ))
    }

    /// Adds a native effect and returns its Core-allocated identity.
    ///
    /// # Errors
    /// Returns an error for an unknown owner, an invalid effect, or failed save.
    pub fn add_internal_effect_with_created_ids(
        &mut self,
        owner: &crate::EffectOwner,
        name: String,
        effect: crate::InternalEffect,
    ) -> Result<super::ApplicationMutation, ApplicationError> {
        let device_id: DeviceId = next_typed_id("device:effect");
        let device = EffectDevice::internal(device_id.clone(), name, effect)
            .map_err(ApplicationError::InvalidCommand)?;
        let session = self.commit(|session, _work| {
            let effects = session.arrangement.effects_mut(owner)?;
            crate::domain::plugin::push_effect(effects, device)
                .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })?;
        Ok(super::ApplicationMutation::one(
            session,
            CreatedEntityKind::Devices,
            device_id.to_string(),
        ))
    }

    /// Builds a native effect insertion and returns the allocated device ID.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or an invalid effect.
    pub fn prepare_internal_effect_with_created_id(
        &self,
        owner: &crate::EffectOwner,
        name: String,
        effect: crate::InternalEffect,
    ) -> Result<(crate::PreparedSession, DeviceId), ApplicationError> {
        let device_id: DeviceId = next_typed_id("device:effect");
        PreparedSession::from_snapshot(&self.core.snapshot(), |session, _work| {
            let effects = session.arrangement.effects_mut(owner)?;
            crate::domain::plugin::push_effect(
                effects,
                EffectDevice::internal(device_id.clone(), name, effect)
                    .map_err(ApplicationError::InvalidCommand)?,
            )
            .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
        .map(|prepared| (prepared, device_id))
    }

    /// Applies native effect parameters as one canonical edit.
    ///
    /// A changed effect type must stay in the same catalog family; switching a
    /// mode replaces the parameter set with the defaults of the new catalog
    /// before `params` is applied over it.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, a device that is not a
    /// native effect, an effect type of another family, a parameter outside the
    /// catalog, or failed save.
    pub fn set_internal_effect(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        effect_type: Option<crate::InternalEffectType>,
        params: std::collections::BTreeMap<String, crate::InternalParamValue>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let effects = session.arrangement.effects_mut(owner)?;
            if !effects.iter().any(|device| device.id == *device_id) {
                return Err(crate::DomainError::UnknownDevice {
                    owner: owner.clone(),
                    device_id: device_id.to_string(),
                }
                .into());
            }
            crate::domain::plugin::update_internal_effect(effects, device_id, effect_type, params)
                .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Builds a channel effect insertion and returns the allocated device ID.
    ///
    /// The prepared session is still uncommitted; the ID is returned so the
    /// Host can carry mutation metadata through runtime validation.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or invalid plugin descriptor.
    pub fn prepare_effect_with_created_id(
        &self,
        owner: &crate::EffectOwner,
        name: String,
        path: String,
        plugin_identifier: Option<String>,
    ) -> Result<(crate::PreparedSession, DeviceId), ApplicationError> {
        let device_id: DeviceId = next_typed_id("device:effect");
        PreparedSession::from_snapshot(&self.core.snapshot(), |session, _work| {
            let effects = session.arrangement.effects_mut(owner)?;
            crate::domain::plugin::push_effect(
                effects,
                EffectDevice::new_with_identifier(device_id.clone(), name, path, plugin_identifier)
                    .map_err(ApplicationError::InvalidCommand)?,
            )
            .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
        .map(|prepared| (prepared, device_id))
    }

    /// Removes one effect device from its owner.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or effect, or failed save.
    pub fn remove_effect(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let effects = session.arrangement.effects_mut(owner)?;
            crate::domain::plugin::remove_effect(effects, device_id)
                .map_err(ApplicationError::InvalidCommand)?;
            remove_device_automation(&mut session.arrangement.automation_lanes, device_id);
            remove_sidechain_routes(&mut session.arrangement, device_id);
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Reorders every effect in one channel.
    ///
    /// # Errors
    /// Returns an error for an unknown owner, incomplete order, or failed save.
    pub fn reorder_effects(
        &mut self,
        owner: &crate::EffectOwner,
        ordered_device_ids: Vec<DeviceId>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let effects = session.arrangement.effects_mut(owner)?;
            crate::domain::plugin::reorder_effects(effects, &ordered_device_ids)
                .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Changes one device's bypass state.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, or failed save.
    pub fn set_device_bypassed(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        bypassed: bool,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            find_device_mut(session, owner, device_id)?.set_bypassed(bypassed);
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Changes one normalized device parameter.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, unsupported instrument,
    /// non-finite value, or failed save.
    pub fn set_device_parameter(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        parameter_index: usize,
        value: f32,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if !value.is_finite() {
            return Err(ApplicationError::InvalidCommand(
                "track device parameter value must be finite".into(),
            ));
        }
        if parameter_index >= MAX_PLUGIN_PARAMETERS {
            return Err(ApplicationError::InvalidCommand(format!(
                "plugin parameter index must be below {MAX_PLUGIN_PARAMETERS}"
            )));
        }
        self.commit(|session, _work| {
            let parameter_values = &mut find_device_mut(session, owner, device_id)?
                .into_plugin("internal devices do not expose parameters")?
                .parameter_values;
            if parameter_values.len() <= parameter_index {
                parameter_values.resize(parameter_index + 1, 0.0);
            }
            parameter_values[parameter_index] = value.clamp(0.0, 1.0);
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Replaces a target's lane while preserving its identity.
    ///
    /// # Errors
    /// Returns an error for invalid targets, points, or a failed save.
    pub fn set_automation_with_created_ids(
        &mut self,
        target: AutomationTarget,
        interpolation: AutomationInterpolation,
        points: Vec<AutomationPoint>,
    ) -> Result<super::ApplicationMutation, ApplicationError> {
        let mut created_entity_ids = super::CreatedEntityIds::new();
        let session = self.commit(|session, _work| {
            if !session.arrangement.has_automation_target(&target) {
                return Err(ApplicationError::InvalidCommand(
                    "unknown automation target".into(),
                ));
            }
            let existing = session
                .arrangement
                .automation_lanes
                .iter()
                .position(|lane| lane.target == target);
            if points.is_empty() {
                if let Some(index) = existing {
                    session.arrangement.automation_lanes.remove(index);
                }
            } else if let Some(index) = existing {
                let lane = &mut session.arrangement.automation_lanes[index];
                lane.interpolation = interpolation;
                lane.points = points;
            } else {
                let id: AutomationLaneId = next_typed_id("automation");
                session.arrangement.automation_lanes.push(AutomationLane {
                    id: id.clone(),
                    target,
                    interpolation,
                    points,
                });
                super::record_created(
                    &mut created_entity_ids,
                    CreatedEntityKind::AutomationLanes,
                    id.to_string(),
                );
            }
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })?;
        Ok(super::ApplicationMutation::new(session, created_entity_ids))
    }

    /// Persists a complete state snapshot emitted by a native Plugin Editor.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, unsupported instrument,
    /// non-finite parameters, or failed save.
    pub fn persist_plugin_state(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        parameter_values: Vec<f32>,
        state_data: Option<String>,
        bypassed: bool,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let mut device = find_device_mut(session, owner, device_id)?;
            device.set_bypassed(bypassed);
            let plugin = device.into_plugin("internal devices do not expose plugin state")?;
            crate::domain::plugin::apply_plugin_state(plugin, parameter_values, state_data)
                .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Applies a native state observation captured by a live plugin editor.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, non-finite parameter
    /// values, or failed save.
    pub fn apply_plugin_observation(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        parameter_values: Vec<f32>,
        state_data: Option<String>,
        program_index: Option<u32>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let plugin = find_device_mut(session, owner, device_id)?
                .into_plugin("internal devices do not expose plugin state")?;
            crate::domain::plugin::apply_plugin_state(plugin, parameter_values, state_data)
                .map_err(ApplicationError::InvalidCommand)?;
            plugin.program_index = program_index;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Replaces a plugin's persisted state from an explicit state document.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, non-finite parameter
    /// values, or failed save.
    pub fn replace_plugin_state(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        parameter_values: Vec<f32>,
        state_data: Option<String>,
        bypassed: bool,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let mut device = find_device_mut(session, owner, device_id)?;
            device.set_bypassed(bypassed);
            let plugin = device.into_plugin("internal devices do not expose plugin state")?;
            crate::domain::plugin::apply_plugin_state(plugin, parameter_values, state_data)
                .map_err(ApplicationError::InvalidCommand)?;
            plugin.program_index = None;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Selects a host-visible plugin program for projection.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, a non-VST3 device, or
    /// failed save.
    pub fn set_plugin_program(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        program_index: u32,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let plugin = find_device_mut(session, owner, device_id)?
                .into_plugin("internal devices do not expose plugin programs")?;
            plugin.program_index = Some(program_index);
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Settles the persisted state captured after a projected program change
    /// into the current program-change revision without adding an undo step.
    ///
    /// # Errors
    /// Returns an error for an unknown owner or device, non-finite parameter
    /// values, or failed save.
    pub fn converge_plugin_state(
        &mut self,
        owner: &crate::EffectOwner,
        device_id: &DeviceId,
        parameter_values: Vec<f32>,
        state_data: Option<String>,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let plugin = find_device_mut(session, owner, device_id)?
                .into_plugin("internal devices do not expose plugin state")?;
            crate::domain::plugin::apply_plugin_state(plugin, parameter_values, state_data)
                .map_err(ApplicationError::InvalidCommand)?;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Marks a Track Plugin as a disabled placeholder after it was found missing.
    pub fn disable_missing_plugin(
        &mut self,
        device_id: &DeviceId,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        self.commit(|session, _work| {
            let plugin = find_any_device_mut(session, device_id)?
                .into_plugin("internal devices cannot be disabled as missing plugins")?;
            if plugin.disabled_placeholder {
                return Err(ApplicationError::InvalidCommand(format!(
                    "track device is already disabled: {device_id}"
                )));
            }
            plugin.disabled_placeholder = true;
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Replaces a Track effect while preserving its slot identity.
    pub fn replace_track_plugin(
        &mut self,
        device_id: &DeviceId,
        device: EffectDevice,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if device.id != *device_id {
            return Err(ApplicationError::InvalidCommand(
                "replacement track device id must match the existing device".into(),
            ));
        }
        self.commit(|session, _work| {
            let changed_plugin = match find_any_device_mut(session, device_id)? {
                DeviceMut::Instrument(_) => {
                    return Err(ApplicationError::InvalidCommand(
                        "VST3 instrument replacement must use an instrument source".into(),
                    ));
                }
                DeviceMut::Effect(current) => {
                    let changed = current.as_vst3().map(|plugin| plugin.path.as_str())
                        != device.as_vst3().map(|plugin| plugin.path.as_str());
                    *current = device;
                    changed
                }
            };
            if changed_plugin {
                remove_device_automation(&mut session.arrangement.automation_lanes, device_id);
            }
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Replaces a VST3 Instrument while preserving its slot identity.
    pub fn replace_track_instrument(
        &mut self,
        device_id: &DeviceId,
        instrument: TrackInstrument,
    ) -> Result<Arc<CreativeSession>, ApplicationError> {
        if instrument.id != *device_id || instrument.as_vst3().is_none() {
            return Err(ApplicationError::InvalidCommand(
                "replacement instrument must be a VST3 instrument with the existing id".into(),
            ));
        }
        self.commit(|session, _work| {
            let changed_plugin = match find_any_device_mut(session, device_id)? {
                DeviceMut::Instrument(current) => {
                    if current.as_vst3().is_none() {
                        return Err(ApplicationError::InvalidCommand(
                            "built-in instruments cannot be replaced as missing plugins".into(),
                        ));
                    }
                    let changed = !same_plugin_identity(current, &instrument);
                    *current = instrument;
                    changed
                }
                DeviceMut::Effect(_) => {
                    return Err(ApplicationError::InvalidCommand(
                        "replacement device is not an instrument".into(),
                    ));
                }
            };
            if changed_plugin {
                remove_device_automation(&mut session.arrangement.automation_lanes, device_id);
            }
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }

    /// Builds a plugin replacement for host runtime validation while
    /// preserving the existing slot identity.
    ///
    /// # Errors
    /// Returns an error when the device or plugin descriptor is invalid.
    pub fn prepare_track_plugin_replacement(
        &self,
        device_id: &DeviceId,
        name: String,
        path: String,
        plugin_identifier: Option<String>,
    ) -> Result<crate::PreparedSession, ApplicationError> {
        PreparedSession::from_snapshot(&self.core.snapshot(), |session, _work| {
            let changed_plugin = match find_any_device_mut(session, device_id)? {
                DeviceMut::Instrument(current) => {
                    if current.as_vst3().is_none() {
                        return Err(ApplicationError::InvalidCommand(
                            "built-in instruments cannot be replaced as missing plugins".into(),
                        ));
                    }
                    let changed = current.as_vst3().is_some_and(|plugin| {
                        plugin.path != path || plugin.plugin_identifier != plugin_identifier
                    });
                    *current = TrackInstrument::vst3_with_identifier(
                        device_id.clone(),
                        name.clone(),
                        path.clone(),
                        plugin_identifier.clone(),
                    )
                    .map_err(ApplicationError::InvalidCommand)?;
                    changed
                }
                DeviceMut::Effect(current) => {
                    let changed = current.as_vst3().is_none_or(|plugin| {
                        plugin.path != path || plugin.plugin_identifier != plugin_identifier
                    });
                    *current = EffectDevice::new_with_identifier(
                        device_id.clone(),
                        name,
                        path,
                        plugin_identifier,
                    )
                    .map_err(ApplicationError::InvalidCommand)?;
                    changed
                }
            };
            if changed_plugin {
                remove_device_automation(&mut session.arrangement.automation_lanes, device_id);
            }
            session.arrangement.revision = session.arrangement.revision.saturating_add(1);
            Ok(())
        })
    }
}

fn same_plugin_identity(left: &TrackInstrument, right: &TrackInstrument) -> bool {
    left.id == right.id
        && matches!((&left.source, &right.source),
        (crate::TrackInstrumentSource::Vst3(left), crate::TrackInstrumentSource::Vst3(right)) if left.path == right.path && left.plugin_identifier == right.plugin_identifier)
}

fn remove_device_automation(lanes: &mut Vec<AutomationLane>, device_id: &DeviceId) {
    lanes.retain(|lane| {
        !matches!(&lane.target, AutomationTarget::DeviceParameter { device_id: id, .. } if id == device_id)
    });
}

fn remove_sidechain_routes(arrangement: &mut crate::Arrangement, device_id: &DeviceId) {
    let removed = arrangement
        .mixer
        .sidechain_sends
        .iter()
        .filter(|send| send.target_device_id == *device_id)
        .map(|send| send.id.clone())
        .collect::<std::collections::HashSet<_>>();
    arrangement
        .mixer
        .sidechain_sends
        .retain(|send| send.target_device_id != *device_id);
    arrangement.automation_lanes.retain(|lane| {
        !matches!(
            &lane.target,
            AutomationTarget::SidechainSendLevel { sidechain_send_id }
                if removed.contains(sidechain_send_id)
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{MemoryStorage, app_core, commit_source, device_id, track_id};

    #[test]
    fn program_convergence_amends_the_program_revision_without_another_undo_step() {
        // Arrange
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument(track_id("track:keys"), "Keys".into());
        let mut instrument = TrackInstrument::vst3(
            device_id("device:synth"),
            "Synth".into(),
            "Synth.vst3".into(),
        )
        .unwrap();
        let plugin = instrument.as_vst3_mut().unwrap();
        plugin.parameter_values = vec![0.25];
        plugin.state_data = Some("old".into());
        track.instrument = Some(instrument);
        session.arrangement.tracks.push(track);
        let storage = MemoryStorage::default();
        let mut core = app_core(session);
        let owner = crate::EffectOwner::Track {
            id: track_id("track:keys"),
        };
        let device = device_id("device:synth");

        // Act
        core.application(&storage, commit_source())
            .set_plugin_program(&owner, &device, 2)
            .unwrap();
        let program_head = core.canonical_state().history.head.number;
        let mut convergence_source = commit_source();
        convergence_source.replace_head = Some(program_head);
        core.application(&storage, convergence_source)
            .converge_plugin_state(&owner, &device, vec![0.75], Some("new".into()))
            .unwrap();

        // Assert
        let state = core.canonical_state();
        assert_eq!(state.history.head.number, program_head + 1);
        let plugin = state.session.arrangement.tracks[0]
            .instrument
            .as_ref()
            .unwrap()
            .as_vst3()
            .unwrap();
        assert_eq!(plugin.program_index, Some(2));
        assert_eq!(plugin.parameter_values, [0.75]);
        assert_eq!(plugin.state_data.as_deref(), Some("new"));

        core.application(&storage, commit_source()).undo().unwrap();
        let undone = core.canonical_state();
        let plugin = undone.session.arrangement.tracks[0]
            .instrument
            .as_ref()
            .unwrap()
            .as_vst3()
            .unwrap();
        assert_eq!(plugin.program_index, None);
        assert_eq!(plugin.parameter_values, [0.25]);
        assert_eq!(plugin.state_data.as_deref(), Some("old"));
    }

    #[test]
    fn device_parameter_rejects_an_index_above_the_plugin_limit() {
        // Arrange
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument(track_id("track:keys"), "Keys".into());
        track.instrument = Some(
            TrackInstrument::vst3(
                device_id("device:synth"),
                "Synth".into(),
                "Synth.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let storage = MemoryStorage::default();
        let mut core = app_core(session);

        // Act
        let error = core
            .application(&storage, commit_source())
            .set_device_parameter(
                &crate::EffectOwner::Track {
                    id: track_id("track:keys"),
                },
                &device_id("device:synth"),
                MAX_PLUGIN_PARAMETERS,
                0.5,
            )
            .unwrap_err();

        // Assert
        assert!(matches!(error, ApplicationError::InvalidCommand(_)));
        let state = core.canonical_state().session;
        let plugin = state.arrangement.tracks[0]
            .instrument
            .as_ref()
            .unwrap()
            .as_vst3()
            .unwrap();
        assert!(plugin.parameter_values.is_empty());
    }
}
