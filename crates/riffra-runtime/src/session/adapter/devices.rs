//! Track device and plugin runtime adapters.

use super::*;
use riffra_core::application::{CreatedEntityIds, CreatedEntityKind};
use riffra_core::{DeviceId, TrackId};

/// Rejects operations that need a resident plugin instance for a device that
/// is bypassed. Bypassed devices hold no instance in the audio engine.
pub(crate) const BYPASSED_DEVICE_MESSAGE: &str =
    "the device is bypassed, so no plugin instance is loaded; unbypass the device first";

fn plugin_device_role(
    session: &riffra_core::CreativeSession,
    device_id: &DeviceId,
) -> Option<riffra_api::output::PluginRole> {
    session
        .arrangement
        .tracks
        .iter()
        .find_map(|track| {
            if track
                .instrument
                .as_ref()
                .is_some_and(|instrument| &instrument.id == device_id)
            {
                return Some(riffra_api::output::PluginRole::Instrument);
            }

            track
                .effects
                .iter()
                .any(|device| &device.id == device_id)
                .then_some(riffra_api::output::PluginRole::Effect)
        })
        .or_else(|| {
            session
                .arrangement
                .mixer
                .buses
                .iter()
                .flat_map(|bus| &bus.effects)
                .chain(&session.arrangement.mixer.master_effects)
                .any(|effect| &effect.id == device_id)
                .then_some(riffra_api::output::PluginRole::Effect)
        })
}

fn device_owner(
    session: &riffra_core::CreativeSession,
    device_id: &DeviceId,
) -> Option<riffra_core::EffectOwner> {
    for track in &session.arrangement.tracks {
        if track
            .instrument
            .as_ref()
            .is_some_and(|instrument| &instrument.id == device_id)
            || track.effects.iter().any(|device| &device.id == device_id)
        {
            return Some(riffra_core::EffectOwner::Track {
                id: track.id.clone(),
            });
        }
    }
    for bus in &session.arrangement.mixer.buses {
        if bus.effects.iter().any(|device| &device.id == device_id) {
            return Some(riffra_core::EffectOwner::Bus { id: bus.id.clone() });
        }
    }
    session
        .arrangement
        .mixer
        .master_effects
        .iter()
        .any(|device| &device.id == device_id)
        .then_some(riffra_core::EffectOwner::Master)
}

fn clear_device_observation<D: RuntimeDriver>(
    context: &SessionContext<'_, D>,
    owner: &riffra_core::EffectOwner,
    device_id: &DeviceId,
) {
    context
        .plugin_observations
        .sync_generation(context.audio.query().runtime_generation());
    context.plugin_observations.clear_timeline_device(
        owner.clone(),
        device_id.clone(),
        context
            .snapshot
            .session
            .arrangement
            .revision
            .saturating_add(1),
    );
}

fn repair_previous_arrangement<D: RuntimeDriver>(
    context: &mut SessionContext<'_, D>,
    original_error: String,
) -> String {
    match sync_arrangement_runtime(context) {
        Ok(_) => format!(
            "Arrangement Runtime rejected the instrument or device candidate; the canonical Session was restored: {original_error}"
        ),
        Err(restore_error) => format!(
            "Arrangement Runtime rejected the instrument or device candidate and the previous graph could not be restored ({restore_error}): {original_error}"
        ),
    }
}
/// Validates a plugin-bearing candidate against the real Arrangement Runtime
/// before persisting it. A failed candidate never becomes part of the
/// canonical Session, and a persistence failure repairs the previous graph.
///
/// Safe Mode runs no Arrangement Runtime, so its candidates commit directly:
/// the edit cannot disturb a graph that does not exist.
pub(super) fn commit_device_arrangement_with_created_ids<D: RuntimeDriver>(
    context: &mut SessionContext<'_, D>,
    prepared: riffra_core::PreparedSession,
    created_entity_ids: CreatedEntityIds,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    if !context.safe_mode
        && let Err(error) = prepare_arrangement_candidate(
            context,
            prepared.session(),
            prepared.work(),
            prepared.sequence(),
        )
    {
        return Err(repair_candidate_error(context, error, false));
    }
    let committed = match context.commit(|mut app| app.commit_prepared(prepared)) {
        Ok(committed) => committed,
        Err(error) => {
            return Err(repair_candidate_error(context, error, !context.safe_mode));
        }
    };
    let mut mutation = committed.0;
    mutation.created_entity_ids = created_entity_ids;
    Ok(mutation)
}

fn repair_candidate_error<D: RuntimeDriver>(
    context: &mut SessionContext<'_, D>,
    error: AdapterError,
    restore_on_conflict: bool,
) -> AdapterError {
    match error {
        conflict @ AdapterError::Conflict { .. } => {
            if restore_on_conflict {
                let _ = repair_previous_arrangement(context, conflict.to_string());
            }
            conflict
        }
        conflict @ AdapterError::ProjectConflict { .. } => conflict,
        AdapterError::RuntimeUnavailable(message) => {
            AdapterError::runtime(repair_previous_arrangement(context, message))
        }
        AdapterError::Native(error) => {
            let descriptor = error.descriptor();
            AdapterError::Native(riffra_engine::NativeAudioError::structured(
                descriptor.kind,
                repair_previous_arrangement(context, descriptor.message),
                descriptor.operation.unwrap_or_default(),
                descriptor.details,
            ))
        }
        AdapterError::CommandFailed(message) => {
            AdapterError::command(repair_previous_arrangement(context, message))
        }
    }
}

pub fn set_track_audio_input(
    context: &mut SessionContext<'_>,
    track_id: &TrackId,
    channel_index: Option<u32>,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let committed = context.commit(|mut app| app.set_track_audio_input(track_id, channel_index))?;
    Ok(committed.0)
}

pub fn set_track_midi_input(
    context: &mut SessionContext<'_>,
    track_id: &TrackId,
    route: MidiInputRoute,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let committed = context.commit(|mut app| app.set_track_midi_input(track_id, route))?;
    Ok(committed.0)
}

pub(crate) fn set_track_vst3_instrument<D: RuntimeDriver>(
    context: &mut SessionContext<'_, D>,
    track_id: &TrackId,
    path: &str,
    plugin_identifier: Option<String>,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    if context.safe_mode {
        return Err(AdapterError::runtime(
            "Safe Mode blocks VST3 loading. Restart Riffra without --safe-mode to connect instruments.",
        ));
    }
    let (name, validated_path, _) = plugins::validated_plugin_with_identifier(
        context.data_root,
        Path::new(path),
        riffra_api::output::PluginRole::Instrument,
        plugin_identifier.as_deref(),
    )?;
    let snapshot = current_session(context)?;
    let existing_id = snapshot
        .arrangement
        .tracks
        .iter()
        .find(|track| track.id == *track_id)
        .and_then(|track| track.instrument.as_ref())
        .map(|instrument| instrument.id.clone());
    let creates_device = existing_id.is_none();
    let previous_instrument_id = existing_id.clone();
    let id = match existing_id {
        Some(id) => id,
        None => DeviceId::new(format!("device:instrument:{track_id}"))
            .map_err(|error| AdapterError::command(error.to_string()))?,
    };
    let instrument = riffra_core::TrackInstrument::vst3_with_identifier(
        id.clone(),
        name,
        validated_path.to_string_lossy().into_owned(),
        plugin_identifier,
    )
    .map_err(AdapterError::command)?;
    if let Some(existing) = &previous_instrument_id {
        let owner = riffra_core::EffectOwner::Track {
            id: track_id.clone(),
        };
        clear_device_observation(context, &owner, existing);
    }
    let prepared = context
        .prepare_core()
        .application(&context.storage, context.source.clone())
        .prepare_track_instrument(track_id, instrument)
        .map_err(AdapterError::from)?;
    let created_entity_ids = if creates_device {
        CreatedEntityIds::from([(CreatedEntityKind::Devices, vec![id.to_string()])])
    } else {
        Default::default()
    };
    commit_device_arrangement_with_created_ids(context, prepared, created_entity_ids)
}

pub fn clear_track_instrument(
    context: &mut SessionContext<'_>,
    track_id: &TrackId,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let session = current_session(context)?;
    let instrument_id = session
        .arrangement
        .tracks
        .iter()
        .find(|track| &track.id == track_id)
        .and_then(|track| track.instrument.as_ref())
        .map(|instrument| instrument.id.clone());
    let committed = if let Some(device_id) = instrument_id {
        let owner = riffra_core::EffectOwner::Track {
            id: track_id.clone(),
        };
        context
            .commit_cleared_plugin(&owner, &device_id, |mut app| {
                app.set_track_instrument(track_id, None)
            })?
            .0
    } else {
        context
            .commit(|mut app| app.set_track_instrument(track_id, None))?
            .0
    };
    Ok(committed)
}

pub(crate) fn add_effect(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    path: &str,
    plugin_identifier: Option<String>,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    if context.safe_mode {
        return Err(AdapterError::runtime(
            "Safe Mode blocks VST3 loading. Restart Riffra without --safe-mode to connect effects.",
        ));
    }
    let (name, validated_path, _) = plugins::validated_plugin_with_identifier(
        context.data_root,
        Path::new(path),
        riffra_api::output::PluginRole::Effect,
        plugin_identifier.as_deref(),
    )?;
    let (prepared, device_id) = context
        .prepare_core()
        .application(&context.storage, context.source.clone())
        .prepare_effect_with_created_id(
            owner,
            name,
            validated_path.to_string_lossy().into_owned(),
            plugin_identifier,
        )
        .map_err(AdapterError::from)?;
    commit_device_arrangement_with_created_ids(
        context,
        prepared,
        CreatedEntityIds::from([(CreatedEntityKind::Devices, vec![device_id.to_string()])]),
    )
}

pub(crate) fn add_internal_effect(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    spec: riffra_api::params::NativeEffectAddSpec,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let (name, effect) = spec.into_effect();
    let (prepared, device_id) = context
        .prepare_core()
        .application(&context.storage, context.source.clone())
        .prepare_internal_effect_with_created_id(owner, name, effect)
        .map_err(AdapterError::from)?;
    commit_device_arrangement_with_created_ids(
        context,
        prepared,
        CreatedEntityIds::from([(CreatedEntityKind::Devices, vec![device_id.to_string()])]),
    )
}

pub(crate) fn set_internal_effect(
    context: &mut SessionContext<'_>,
    params: riffra_api::params::InternalEffectSetParams,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let committed = context.commit(|mut app| {
        app.set_internal_effect(
            &params.owner,
            &params.device_id,
            params.effect_type,
            params.params,
        )
    })?;
    Ok(committed.0)
}

pub fn remove_effect(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    device_id: &DeviceId,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let (committed, _) = context.commit_cleared_plugin(owner, device_id, |mut app| {
        app.remove_effect(owner, device_id)
    })?;
    Ok(committed)
}

pub fn reorder_effects(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    ordered_device_ids: &[DeviceId],
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let committed =
        context.commit(|mut app| app.reorder_effects(owner, ordered_device_ids.to_owned()))?;
    Ok(committed.0)
}

pub fn set_device_bypassed(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    device_id: &DeviceId,
    bypassed: bool,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let (mutation, _) = context.commit_cleared_plugin(owner, device_id, |mut app| {
        app.set_device_bypassed(owner, device_id, bypassed)
    })?;
    wait_for_projection_key(
        context,
        mutation.canonical.sequence,
        mutation.canonical.session.arrangement.revision,
    )?;
    Ok(mutation)
}

/// Waits for the runtime projection matching the context snapshot before
/// reading a device on the native timeline, so the read cannot observe a graph
/// that is being replaced. The wait runs without holding a canonical lock, and
/// states outside the projection lifecycle (Safe Mode, a runtime that never
/// projected this key) fall straight through.
fn wait_for_device_projection<D: RuntimeDriver>(
    context: &SessionContext<'_, D>,
) -> Result<(), AdapterError> {
    wait_for_projection_key(
        context,
        context.snapshot.sequence,
        context.snapshot.session.arrangement.revision,
    )
}

fn wait_for_projection_key<D: RuntimeDriver>(
    context: &SessionContext<'_, D>,
    sequence: u64,
    session_revision: u64,
) -> Result<(), AdapterError> {
    match context
        .runtime
        .wait_for_native_projection(riffra_core::ProjectionKey {
            sequence,
            session_revision,
        })
        .map_err(|error| AdapterError::CommandFailed(error.to_string()))?
    {
        riffra_engine::runtime::ProjectionWait::Ready
        | riffra_engine::runtime::ProjectionWait::Missing => Ok(()),
    }
}

pub fn set_device_parameter(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    device_id: &DeviceId,
    parameter_index: u32,
    value: Option<f32>,
    display: Option<String>,
    nearest: bool,
) -> Result<riffra_api::output::DeviceParameterMutationResult, AdapterError> {
    if nearest && display.is_none() {
        return Err("nearest requires numeric display text".into());
    }
    if value.is_some() == display.is_some() || value.is_some_and(|value| !value.is_finite()) {
        return Err("select exactly one finite value or display text".into());
    }
    let internal = crate::dispatcher::internal_effect_device(
        &context.snapshot.session.arrangement,
        owner,
        device_id,
    )
    .map_err(AdapterError::command)?
    .map(|(_, effect)| effect.clone());
    if let Some(effect) = internal {
        let value = value.map(|value| value.clamp(0.0, 1.0));
        return set_internal_device_parameter(
            context,
            owner,
            device_id,
            &effect,
            parameter_index,
            value,
            display,
        );
    }
    {
        let session = current_session(context)?;
        let device = session
            .arrangement
            .device(owner, device_id)
            .map_err(|error| AdapterError::command(error.to_string()))?;
        if device.internal_effect().is_some() {
            return Err(AdapterError::command(
                "native effects are not addressed by VST3 parameter index",
            ));
        }
        if device.plugin().is_none() {
            return Err(AdapterError::command(
                "built-in instruments do not expose parameters",
            ));
        }
        if device.bypassed() {
            return Err(AdapterError::command(BYPASSED_DEVICE_MESSAGE));
        }
    }
    wait_for_device_projection(context)?;
    let before = context
        .audio
        .query()
        .list_device_parameters(owner, device_id)?;
    let parameter = before
        .iter()
        .find(|parameter| parameter.index == parameter_index)
        .ok_or_else(|| AdapterError::command("device parameter index is invalid"))?
        .clone();
    let resolved_value = match (value, display) {
        (Some(value), None) => value.clamp(0.0, 1.0),
        (None, Some(display)) if nearest => {
            resolve_nearest_parameter(context, owner, device_id, &parameter, &display)?
        }
        (None, Some(display)) => {
            let parameter_id = parameter.parameter_id.as_deref().ok_or_else(|| {
                AdapterError::command("plugin parameter does not expose a stable parameter ID")
            })?;
            let value = context.audio.query().device_parameter_value_for_text(
                owner,
                device_id,
                parameter_id,
                &display,
                false,
            )?;
            (value as f32).clamp(0.0, 1.0)
        }
        (Some(_), Some(_)) | (None, None) => unreachable!("validated above"),
    };
    let (mutation, _) = context.commit_cleared_plugin(owner, device_id, |mut app| {
        app.set_device_parameter(owner, device_id, parameter_index as usize, resolved_value)
    })?;
    wait_for_projection_key(
        context,
        mutation.canonical.sequence,
        mutation.canonical.session.arrangement.revision,
    )?;
    let after = context
        .audio
        .query()
        .list_device_parameters(owner, device_id)?;
    let (parameter, changed_parameters) = parameter_changes(&before, after, parameter_index)?;
    Ok(riffra_api::output::DeviceParameterMutationResult {
        mutation,
        parameter: Box::new(parameter),
        changed_parameters,
    })
}

fn resolve_nearest_parameter(
    context: &SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    device_id: &DeviceId,
    parameter: &riffra_api::output::DeviceParameterInfo,
    display: &str,
) -> Result<f32, AdapterError> {
    let (requested, requested_unit) = parse_numeric_display(display)
        .ok_or_else(|| AdapterError::command("nearest requires numeric display text"))?;
    if !parameter.choices.is_empty() {
        let mut best: Option<(f64, f32)> = None;
        for choice in &parameter.choices {
            let Some((value, unit)) = parse_numeric_display(&choice.display_value) else {
                continue;
            };
            if !units_match(&requested_unit, &unit) {
                continue;
            }
            let distance = (value - requested).abs();
            if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, choice.value));
            }
        }
        return best.map(|(_, value)| value).ok_or_else(|| {
            AdapterError::command("plugin display approximation failed: no matching choice")
        });
    }
    let label_unit = normalize_unit(&parameter.label);
    let fallback_unit = if requested_unit.is_empty() {
        label_unit
    } else {
        requested_unit.clone()
    };
    let mut probes = Vec::new();
    let read = |position: f32| -> Result<f64, AdapterError> {
        let text = context.audio.query().device_parameter_display_value(
            owner,
            device_id,
            parameter.index,
            position,
        )?;
        if let Some((value, unit)) = parse_numeric_display(&text) {
            if !units_match(&fallback_unit, &unit) {
                return Err(AdapterError::command(
                    "plugin display approximation failed: display has a different unit",
                ));
            }
            return Ok(value);
        }
        let normalized = normalize_unit(&text);
        if fallback_unit == "db"
            && matches!(
                normalized.as_str(),
                "-inf" | "-infinity" | "-infdb" | "-infinitydb"
            )
        {
            return Ok(f64::NEG_INFINITY);
        }
        Err(AdapterError::command(
            "plugin display approximation failed: display is non-numeric",
        ))
    };
    let sample_count = if parameter.discrete && parameter.step_count >= 2 {
        if parameter.step_count > 4096 {
            return Err(AdapterError::command(
                "plugin display approximation failed: unsupported parameter steps",
            ));
        }
        parameter.step_count
    } else {
        17
    };
    let mut best_position = 0.0_f32;
    let mut best_error = f64::INFINITY;
    let mut consider = |position: f32, value: f64| {
        let distance = (value - requested).abs();
        if distance < best_error {
            best_error = distance;
            best_position = position;
        }
    };
    let mut first = None;
    let mut last = None;
    for index in 0..sample_count {
        let position = index as f32 / (sample_count - 1) as f32;
        let value = read(position)?;
        probes.push((position, value));
        if first.is_none() {
            first = Some(value);
        }
        last = Some(value);
        consider(position, value);
    }
    let increasing = last.unwrap_or(0.0) >= first.unwrap_or(0.0);
    for pair in probes.windows(2) {
        let (left, right) = (pair[0].1, pair[1].1);
        if (increasing && right < left) || (!increasing && right > left) {
            return Err(AdapterError::command(
                "plugin display approximation failed: display is not monotonic",
            ));
        }
    }
    let minimum = first.unwrap_or(0.0).min(last.unwrap_or(0.0));
    let maximum = first.unwrap_or(0.0).max(last.unwrap_or(0.0));
    if requested < minimum || requested > maximum {
        return Err(AdapterError::command(
            "plugin display approximation failed: requested value is outside the displayed range",
        ));
    }
    if !parameter.discrete {
        let mut low_position = 0.0_f32;
        let mut high_position = 1.0_f32;
        let mut low_value = first.unwrap_or(0.0);
        let mut high_value = last.unwrap_or(0.0);
        for _ in 0..24 {
            let middle_position = (low_position + high_position) * 0.5;
            if middle_position == low_position || middle_position == high_position {
                break;
            }
            let value = read(middle_position)?;
            if (increasing && (value < low_value || value > high_value))
                || (!increasing && (value > low_value || value < high_value))
            {
                return Err(AdapterError::command(
                    "plugin display approximation failed: display is not monotonic",
                ));
            }
            consider(middle_position, value);
            if (increasing && value < requested) || (!increasing && value > requested) {
                low_position = middle_position;
                low_value = value;
            } else {
                high_position = middle_position;
                high_value = value;
            }
        }
    }
    Ok(best_position)
}

fn parse_numeric_display(text: &str) -> Option<(f64, String)> {
    let text = text.trim();
    let bytes = text.as_bytes();
    let mut index = 0;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        index += 1;
    }
    let mut digits = 0;
    let mut dot = false;
    while index < bytes.len() {
        match bytes[index] {
            b'0'..=b'9' => {
                digits += 1;
                index += 1;
            }
            b'.' if !dot => {
                dot = true;
                index += 1;
            }
            _ => break,
        }
    }
    if digits == 0 {
        return None;
    }
    let value = text[..index].parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    let unit = text[index..].trim();
    if unit.chars().any(|character| character.is_ascii_digit()) {
        return None;
    }
    Some((value, normalize_unit(unit)))
}

fn normalize_unit(unit: &str) -> String {
    unit.trim()
        .to_ascii_lowercase()
        .replace(char::is_whitespace, "")
}

fn units_match(expected: &str, actual: &str) -> bool {
    expected.is_empty() || actual.is_empty() || expected == actual
}

fn set_internal_device_parameter(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    device_id: &DeviceId,
    effect: &riffra_core::InternalEffect,
    parameter_index: u32,
    value: Option<f32>,
    display: Option<String>,
) -> Result<riffra_api::output::DeviceParameterMutationResult, AdapterError> {
    let value = match (value, display) {
        (Some(value), None) => value,
        _ => {
            return Err(AdapterError::command(
                "native effect parameters are set by normalized value or effect.native.set",
            ));
        }
    };
    let parameter = crate::dispatcher::internal_parameter_at(effect, parameter_index)
        .map_err(AdapterError::command)?;
    let physical = parameter.from_normalized(f64::from(value));
    let (mutation, session) = context.commit(|mut app| {
        app.set_internal_effect(
            owner,
            device_id,
            None,
            std::collections::BTreeMap::from([(parameter.id.clone(), physical)]),
        )
    })?;
    let updated = crate::dispatcher::internal_effect_device(&session.arrangement, owner, device_id)
        .map_err(AdapterError::command)?
        .ok_or_else(|| AdapterError::command("the native effect disappeared from the chain"))?
        .1;
    let parameter = crate::dispatcher::internal_effect_parameters(updated)
        .into_iter()
        .find(|parameter| parameter.index == parameter_index)
        .ok_or_else(|| AdapterError::command("device parameter missing after setting"))?;
    Ok(riffra_api::output::DeviceParameterMutationResult {
        mutation,
        parameter: Box::new(parameter),
        changed_parameters: Vec::new(),
    })
}

fn parameter_changes(
    before: &[riffra_api::output::DeviceParameterInfo],
    mut after: Vec<riffra_api::output::DeviceParameterInfo>,
    parameter_index: u32,
) -> Result<
    (
        riffra_api::output::DeviceParameterInfo,
        Vec<riffra_api::output::DeviceParameterInfo>,
    ),
    AdapterError,
> {
    let target = after
        .iter()
        .position(|parameter| parameter.index == parameter_index)
        .ok_or_else(|| AdapterError::command("device parameter missing after setting"))?;
    let parameter = after.remove(target);
    after.retain(|current| {
        before
            .iter()
            .find(|previous| previous.index == current.index)
            .is_none_or(|previous| {
                previous.name != current.name
                    || previous.display_value != current.display_value
                    || previous.value != current.value
            })
    });
    after.sort_by_key(|parameter| parameter.index);
    Ok((parameter, after))
}

pub fn open_plugin_editor(
    context: &mut SessionContext<'_>,
    owner: &riffra_core::EffectOwner,
    device_id: &DeviceId,
    window_anchor: Option<riffra_api::params::EditorWindowAnchor>,
) -> Result<(), AdapterError> {
    let session = current_session(context)?;
    let device = session
        .arrangement
        .device(owner, device_id)
        .map_err(|error| AdapterError::command(error.to_string()))?;
    if device.internal_effect().is_some() {
        return Err("native effects do not provide a plugin editor".into());
    }
    if device.plugin().is_none() {
        return Err("built-in instruments do not provide a plugin editor".into());
    }
    if device.bypassed() {
        return Err(AdapterError::command(BYPASSED_DEVICE_MESSAGE));
    }
    drop(session);
    let project_id = context
        .storage
        .project_id()
        .map_err(|error| AdapterError::runtime(error.to_string()))?;
    context
        .audio
        .ephemeral()
        .open_plugin_editor(&project_id, owner, device_id, window_anchor)?;
    Ok(())
}

/// Rewrites every canonical Asset reference pointed to by `asset_id` to the
/// user's new file and persists the updated session. The Asset's
/// `content_location` is also updated so future operations resolve to the new
/// path.
pub fn relink_missing_dependency(
    context: &mut SessionContext<'_>,
    asset_id: AssetId,
    new_path: &str,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let session = current_session(context)?;
    if !session
        .arrangement
        .audio_clips
        .iter()
        .any(|clip| clip.asset_id == asset_id)
    {
        return Err(format!("Asset is not referenced by the project: {asset_id}").into());
    }
    let new_path = Path::new(new_path);
    if !new_path.is_file() {
        return Err(format!("Replacement asset does not exist: {}", new_path.display()).into());
    }
    let name = new_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("audio");
    let new_asset_id = riffra_host::register(
        &context.library_db,
        AssetKind::Audio,
        name,
        &new_path.to_string_lossy(),
        Some(riffra_core::Provenance::imported()),
    )?;
    let committed =
        context.commit(|mut app| app.replace_asset_references(&asset_id, new_asset_id))?;
    Ok(committed.0)
}

/// Marks a missing plugin device as a disabled placeholder so it no longer
/// surfaces as a missing dependency. The session is persisted through the
/// canonical commit.
pub fn disable_missing_plugin(
    context: &mut SessionContext<'_>,
    device_id: &DeviceId,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let session = current_session(context)?;
    let committed = if let Some(owner) = device_owner(&session, device_id) {
        context
            .commit_cleared_plugin(&owner, device_id, |mut app| {
                app.disable_missing_plugin(device_id)
            })?
            .0
    } else {
        context
            .commit(|mut app| app.disable_missing_plugin(device_id))?
            .0
    };
    Ok(committed)
}

/// Replaces an unresolved Track Device in place so its chain position and id
/// remain stable while the plugin binary and plugin state are refreshed.
pub(crate) fn replace_missing_track_plugin(
    context: &mut SessionContext<'_>,
    device_id: &DeviceId,
    new_path: &str,
) -> Result<riffra_api::output::ArrangementMutationResult, AdapterError> {
    let path = Path::new(new_path.trim());
    let session = current_session(context).map_err(AdapterError::command)?;
    if session
        .arrangement
        .effect_device(device_id)
        .is_some_and(|effect| effect.as_internal().is_some())
    {
        return Err(AdapterError::command(
            "native effects do not reference a VST3 plugin",
        ));
    }
    let role = plugin_device_role(&session, device_id).ok_or_else(|| {
        AdapterError::command(format!(
            "Track plugin device is not registered: {device_id}"
        ))
    })?;
    let (name, validated_path, plugin_identifier) =
        plugins::validated_plugin(context.data_root, path, role)?;
    if let Some(owner) = device_owner(&session, device_id) {
        clear_device_observation(context, &owner, device_id);
    }
    let prepared = context
        .prepare_core()
        .application(&context.storage, context.source.clone())
        .prepare_track_plugin_replacement(
            device_id,
            name,
            validated_path.to_string_lossy().into_owned(),
            plugin_identifier,
        )
        .map_err(AdapterError::from)?;
    commit_device_arrangement_with_created_ids(context, prepared, Default::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{CreativeSession, EffectDevice, TimelineTick, Track, TrackKind};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn parameter_readback_reports_target_and_sorted_changes() {
        let parameter = |index| {
            serde_json::from_value::<riffra_api::output::DeviceParameterInfo>(serde_json::json!({
                "parameterId":null,"index":index,"name":"Gain","value":0.5,
                "defaultValue":0.5,"automatable":true,"displayValue":"50%",
                "label":"","discrete":false,"stepCount":0,"choices":[]
            }))
            .unwrap()
        };
        let before: Vec<_> = (0..5).map(parameter).collect();
        let mut after = before.clone();
        after[0].value = 0.75;
        after[1].display_value = "new display".into();
        after[3].name = Some("new name".into());
        after[4].value = 0.25;
        after.reverse();

        let (target, changed) = parameter_changes(&before, after, 0).unwrap();

        assert_eq!(target.index, 0);
        assert_eq!(target.value, 0.75);
        assert_eq!(
            changed.iter().map(|p| p.index).collect::<Vec<_>>(),
            [1, 3, 4]
        );
        assert_eq!(changed[0].display_value, "new display");
        assert_eq!(changed[1].name.as_deref(), Some("new name"));
        assert_eq!(changed[2].value, 0.25);
    }

    struct CandidateRuntimeDriver {
        fail_prepare: AtomicBool,
        generation: AtomicU64,
        pending: Mutex<Option<u64>>,
        loaded: Mutex<Vec<u64>>,
        commit_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    }

    impl CandidateRuntimeDriver {
        fn new(fail_prepare: bool) -> Self {
            Self {
                fail_prepare: AtomicBool::new(fail_prepare),
                generation: AtomicU64::new(1),
                pending: Mutex::new(None),
                loaded: Mutex::new(Vec::new()),
                commit_hook: Mutex::new(None),
            }
        }

        fn set_commit_hook(&self, hook: Arc<dyn Fn() + Send + Sync>) {
            *self.commit_hook.lock().unwrap() = Some(hook);
        }
    }

    impl riffra_engine::runtime::ProjectionDriver for CandidateRuntimeDriver {
        fn prepare_timeline_snapshot(
            &self,
            snapshot: &riffra_engine::execution::TimelineSnapshot,
            _progress: &dyn Fn(riffra_api::output::RuntimeLoadStep),
        ) -> Result<(), riffra_engine::RuntimeError> {
            if self.fail_prepare.swap(false, Ordering::AcqRel) {
                return Err(riffra_engine::RuntimeError::NativeRejected(
                    "Candidate graph was rejected.".into(),
                ));
            }
            *self.pending.lock().unwrap() = Some(snapshot.revision);
            Ok(())
        }

        fn commit_timeline_snapshot(
            &self,
            _timeout: Duration,
        ) -> Result<(), riffra_engine::RuntimeError> {
            if let Some(hook) = self.commit_hook.lock().unwrap().take() {
                hook();
            }
            let revision = self.pending.lock().unwrap().take().ok_or_else(|| {
                riffra_engine::RuntimeError::NativeRejected(
                    "No prepared timeline snapshot is available.".into(),
                )
            })?;
            self.loaded.lock().unwrap().push(revision);
            Ok(())
        }

        fn discard_timeline_snapshot(
            &self,
            _timeout: Duration,
        ) -> Result<(), riffra_engine::RuntimeError> {
            self.pending.lock().unwrap().take();
            Ok(())
        }

        fn runtime_generation(&self) -> u64 {
            self.generation.load(Ordering::Relaxed)
        }
    }

    impl riffra_engine::runtime::TransportDriver for CandidateRuntimeDriver {
        fn set_transport_starting(&self) -> Result<(), riffra_engine::RuntimeError> {
            Ok(())
        }

        fn play_timeline(&self) -> Result<(), riffra_engine::RuntimeError> {
            Ok(())
        }

        fn pause_timeline(&self) -> Result<(), riffra_engine::RuntimeError> {
            Ok(())
        }

        fn stop_timeline(&self) -> Result<(), riffra_engine::RuntimeError> {
            Ok(())
        }
    }

    fn plugin_base_session() -> CreativeSession {
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::audio(
            "track:plugin".try_into().unwrap(),
            "Plugin Track".into(),
        ));
        session
    }

    fn project(root: &Path, session: CreativeSession) -> riffra_host::open_project::ProjectCell {
        riffra_host::open_project::ProjectCell::new(crate::test_support::open_project(
            root,
            "01900000-0000-7000-8000-000000000001",
            session,
            0,
        ))
    }

    fn candidate_context<'a, D: RuntimeDriver>(
        root: &'a Path,
        runtime: &'a riffra_engine::RuntimeReconciler<D>,
        audio: &'a riffra_engine::AudioSupervisor,
        project: &'a riffra_host::open_project::ProjectCell,
    ) -> SessionContext<'a, D> {
        let snapshot = project.read().canonical.clone();
        let storage = project
            .write(crate::test_support::commit_source())
            .project()
            .storage
            .clone();
        SessionContext {
            project,
            snapshot,
            writer: None,
            source: crate::test_support::commit_source(),
            audio,
            runtime,
            plugin_observations: Arc::new(crate::host::observations::PluginObservations::default()),
            storage,
            data_root: root,
            library_db: riffra_host::LibraryDb::open(root).unwrap(),
            built_in_instruments: crate::test_support::empty_built_in_catalog(),
            safe_mode: false,
            publish: &|_writer, committed| riffra_api::output::ArrangementMutationResult {
                canonical: crate::client_state::canonical_state(&committed.snapshot.canonical),
                projection: riffra_api::output::ArrangementProjectionOutcome::NotRequired,
                created_entity_ids: Default::default(),
            },
        }
    }

    fn prepared_plugin_candidate<D: RuntimeDriver>(
        context: &SessionContext<'_, D>,
    ) -> riffra_core::PreparedSession {
        context
            .prepare_core()
            .application(&context.storage, context.source.clone())
            .prepare_effect_with_created_id(
                &riffra_core::EffectOwner::Track {
                    id: "track:plugin".try_into().unwrap(),
                },
                "Candidate".into(),
                r"C:\plugins\Candidate.vst3".into(),
                None,
            )
            .unwrap()
            .0
    }

    #[test]
    fn rejected_plugin_candidate_restores_the_canonical_runtime() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-candidate-rejected-{}",
            riffra_core::now_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let session = plugin_base_session();
        let driver = Arc::new(CandidateRuntimeDriver::new(true));
        let runtime = riffra_engine::RuntimeReconciler::with_status_listener(
            Arc::clone(&driver),
            Arc::new(|_| {}),
        )
        .unwrap();
        let audio = riffra_engine::AudioSupervisor::offline("test");
        let core = project(&root, session);
        crate::test_support::break_revision_storage(&root, "01900000-0000-7000-8000-000000000001");
        let mut context = candidate_context(&root, &runtime, &audio, &core);

        // Act
        let candidate = prepared_plugin_candidate(&context);
        let result =
            commit_device_arrangement_with_created_ids(&mut context, candidate, Default::default());

        // Assert
        assert!(result.is_err());
        assert!(
            core.read().canonical.clone().session.arrangement.tracks[0]
                .effects
                .is_empty()
        );
        assert_eq!(driver.loaded.lock().unwrap().as_slice(), [0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn candidate_sequence_conflict_restores_the_newer_canonical_session() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-candidate-conflict-{}",
            riffra_core::now_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let session = plugin_base_session();
        let driver = Arc::new(CandidateRuntimeDriver::new(false));
        let runtime = riffra_engine::RuntimeReconciler::with_status_listener(
            Arc::clone(&driver),
            Arc::new(|_| {}),
        )
        .unwrap();
        let audio = riffra_engine::AudioSupervisor::offline("test");
        let core = Arc::new(project(&root, session));
        let hook_core = Arc::clone(&core);
        driver.set_commit_hook(Arc::new(move || {
            let committed = hook_core
                .write(crate::test_support::commit_source())
                .commit(|mut app| app.add_track_with_created_ids("Concurrent", TrackKind::Audio))
                .unwrap();
            assert_eq!(committed.snapshot.canonical.sequence, 1);
        }));
        let mut context = candidate_context(&root, &runtime, &audio, core.as_ref());

        // Act
        let candidate = prepared_plugin_candidate(&context);
        let result =
            commit_device_arrangement_with_created_ids(&mut context, candidate, Default::default());

        // Assert
        assert!(matches!(
            result,
            Err(AdapterError::Conflict {
                expected_sequence: 0,
                current_sequence: 1,
            })
        ));
        let current = core.read().canonical.clone().session;
        assert_eq!(current.arrangement.revision, 1);
        assert!(current.arrangement.tracks[0].effects.is_empty());
        assert_eq!(driver.loaded.lock().unwrap().last(), Some(&1));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn stale_plugin_candidate_is_rejected_before_runtime_prepare() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-candidate-stale-{}",
            riffra_core::now_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let driver = Arc::new(CandidateRuntimeDriver::new(false));
        let runtime = riffra_engine::RuntimeReconciler::with_status_listener(
            Arc::clone(&driver),
            Arc::new(|_| {}),
        )
        .unwrap();
        let audio = riffra_engine::AudioSupervisor::offline("test");
        let core = project(&root, plugin_base_session());
        let mut context = candidate_context(&root, &runtime, &audio, &core);
        let candidate = prepared_plugin_candidate(&context);
        let committed = core
            .write(crate::test_support::commit_source())
            .commit(|mut app| app.add_marker_with_created_ids(TimelineTick(7), "concurrent".into()))
            .unwrap();
        assert_eq!(committed.snapshot.canonical.sequence, 1);

        // Act
        let result =
            commit_device_arrangement_with_created_ids(&mut context, candidate, Default::default());

        // Assert
        assert!(matches!(
            result,
            Err(AdapterError::Conflict {
                expected_sequence: 0,
                current_sequence: 1,
            })
        ));
        assert!(driver.loaded.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn plugin_persistence_failure_restores_the_previous_graph() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-candidate-persistence-{}",
            riffra_core::now_ms()
        ));
        let session = plugin_base_session();
        let driver = Arc::new(CandidateRuntimeDriver::new(false));
        let runtime = riffra_engine::RuntimeReconciler::with_status_listener(
            Arc::clone(&driver),
            Arc::new(|_| {}),
        )
        .unwrap();
        let audio = riffra_engine::AudioSupervisor::offline("test");
        let core = project(&root, session);
        crate::test_support::break_revision_storage(&root, "01900000-0000-7000-8000-000000000001");
        let mut context = candidate_context(&root, &runtime, &audio, &core);

        // Act
        let candidate = prepared_plugin_candidate(&context);
        let result =
            commit_device_arrangement_with_created_ids(&mut context, candidate, Default::default());

        // Assert
        assert!(result.is_err());
        assert!(
            core.read().canonical.clone().session.arrangement.tracks[0]
                .effects
                .is_empty()
        );
        assert_eq!(driver.loaded.lock().unwrap().as_slice(), [1, 0]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn plugin_editor_state_survives_canonical_session_round_trip() {
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-state-round-trip-{}",
            riffra_core::now_ms()
        ));
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:guitar".try_into().unwrap(), "Guitar".into());
        track.effects.push(
            EffectDevice::new(
                "device:amp".try_into().unwrap(),
                "Amp".into(),
                r"C:\plugins\Amp.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let mut bus = riffra_core::MixBus {
            id: "bus:group".into(),
            name: "Group".into(),
            kind: riffra_core::MixBusKind::Group,
            gain_db: 0.0,
            pan: 0.0,
            pan_law: riffra_core::PanLaw::default(),
            effects: vec![],
        };
        bus.effects.push(
            EffectDevice::new(
                "device:bus".try_into().unwrap(),
                "Bus Effect".into(),
                "Bus.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.mixer.buses.push(bus);
        session.arrangement.mixer.master_effects.push(
            EffectDevice::new(
                "device:master".try_into().unwrap(),
                "Master Effect".into(),
                "Master.vst3".into(),
            )
            .unwrap(),
        );
        let core = project(&root, session);
        let saved = core
            .write(crate::test_support::commit_source())
            .commit(|mut app| {
                app.persist_plugin_state(
                    &riffra_core::EffectOwner::Track {
                        id: "track:guitar".try_into().unwrap(),
                    },
                    &"device:amp".try_into().unwrap(),
                    vec![0.25, 0.75],
                    Some("opaque-state".into()),
                    true,
                )
            })
            .unwrap()
            .value;
        assert_eq!(
            saved.arrangement.tracks[0].effects[0]
                .as_vst3()
                .unwrap()
                .parameter_values,
            [0.25, 0.75]
        );
        for (owner, id) in [
            (
                riffra_core::EffectOwner::Bus {
                    id: "bus:group".into(),
                },
                "device:bus",
            ),
            (riffra_core::EffectOwner::Master, "device:master"),
        ] {
            let _ = core
                .write(crate::test_support::commit_source())
                .commit(|mut app| {
                    app.persist_plugin_state(
                        &owner,
                        &id.try_into().unwrap(),
                        vec![0.25, 0.75],
                        Some("opaque-state".into()),
                        true,
                    )
                })
                .unwrap();
        }
        let restored = core
            .write(crate::test_support::commit_source())
            .project()
            .storage
            .load()
            .unwrap()
            .head;
        for device in [
            &restored.arrangement.tracks[0].effects[0],
            &restored.arrangement.mixer.buses[0].effects[0],
            &restored.arrangement.mixer.master_effects[0],
        ] {
            let plugin = device.as_vst3().unwrap();
            assert_eq!(plugin.parameter_values, [0.25, 0.75]);
            assert_eq!(plugin.state_data.as_deref(), Some("opaque-state"));
            assert!(device.bypassed);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn bypass_toggles_canonical_state_without_a_live_command() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-device-bypass-adapter-{}",
            riffra_core::now_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:guitar".try_into().unwrap(), "Guitar".into());
        let mut device = EffectDevice::new(
            "device:amp".try_into().unwrap(),
            "Amp".into(),
            r"C:\plugins\Amp.vst3".into(),
        )
        .unwrap();
        device.bypassed = true;
        track.effects.push(device);
        session.arrangement.tracks.push(track);
        // The offline supervisor has no live sidecar, so any live command
        // fails; bypass changes now travel only through canonical projection.
        let audio = riffra_engine::AudioSupervisor::offline("test");
        let runtime = riffra_engine::RuntimeReconciler::with_status_listener(
            Arc::new(audio.clone()),
            Arc::new(|_| {}),
        )
        .unwrap();
        let core = project(&root, session);
        let owner = riffra_core::EffectOwner::Track {
            id: "track:guitar".try_into().unwrap(),
        };

        // Act / Assert: waking the bypassed device needs no live command.
        let mut context = candidate_context(&root, &runtime, &audio, &core);
        let mutation = set_device_bypassed(
            &mut context,
            &owner,
            &"device:amp".try_into().unwrap(),
            false,
        )
        .unwrap();
        assert!(!mutation.canonical.session.arrangement.tracks[0].effects[0].bypassed);
        drop(context);

        // Act / Assert: bypassing again commits without any live command.
        let mut context = candidate_context(&root, &runtime, &audio, &core);
        let mutation = set_device_bypassed(
            &mut context,
            &owner,
            &"device:amp".try_into().unwrap(),
            true,
        )
        .unwrap();
        assert!(mutation.canonical.session.arrangement.tracks[0].effects[0].bypassed);
        assert!(core.read().canonical.session.arrangement.tracks[0].effects[0].bypassed);
        drop(context);
        let _ = std::fs::remove_dir_all(root);
    }
}
