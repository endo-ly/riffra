//! Observation points of a capture, resolved against the canonical arrangement.

use super::signal_path::{SignalPath, SignalTarget, signal_path};
use riffra_api::params::{CaptureTarget, RenderCaptureParams};
use riffra_core::{
    Arrangement, CreativeSession, DeviceId, EffectDevice, EffectOwner, InternalEffectCatalog,
    MixBusKind, TrackId, WorkState,
};
use std::collections::BTreeSet;

/// Every output one capture writes, after the all-Tracks, all-Buses, and all-reductions requests
/// are expanded.
#[derive(Debug)]
pub(super) struct ResolvedCapture {
    pub(super) targets: Vec<CaptureTarget>,
    pub(super) gain_reductions: Vec<DeviceId>,
}

impl ResolvedCapture {
    /// Channels that own the observation points.
    pub(super) fn signal_targets(&self, arrangement: &Arrangement) -> Vec<SignalTarget> {
        let effect_owner = |device_id: &DeviceId| {
            arrangement
                .device_owner(device_id)
                .expect("a resolved capture observes existing effects")
                .into()
        };
        self.targets
            .iter()
            .map(|target| match target {
                CaptureTarget::Track { id } | CaptureTarget::TrackSource { id } => {
                    SignalTarget::Track(id.clone())
                }
                CaptureTarget::Bus { id } => SignalTarget::Bus(id.clone()),
                CaptureTarget::Master => SignalTarget::Master,
                CaptureTarget::EffectInput { device_id }
                | CaptureTarget::EffectOutput { device_id } => effect_owner(device_id),
            })
            .chain(self.gain_reductions.iter().map(effect_owner))
            .collect()
    }

    /// Effects that must be present in the executed graph.
    pub(super) fn observed_effects(&self) -> impl Iterator<Item = &DeviceId> {
        self.targets
            .iter()
            .filter_map(|target| match target {
                CaptureTarget::EffectInput { device_id }
                | CaptureTarget::EffectOutput { device_id } => Some(device_id),
                CaptureTarget::Track { .. }
                | CaptureTarget::TrackSource { .. }
                | CaptureTarget::Bus { .. }
                | CaptureTarget::Master => None,
            })
            .chain(&self.gain_reductions)
    }
}

fn require_processed(
    arrangement: &Arrangement,
    processed: &SignalPath,
    owner: EffectOwner,
) -> Result<(), String> {
    if processed.contains(&owner.clone().into()) {
        return Ok(());
    }
    Err(format!(
        "'{}' is not processed in this render: it is muted, outside the solo, or has no input",
        owner_name(arrangement, &owner)
    ))
}

/// Channels the mix hears, together with the Tracks captured regardless of mute and solo.
fn processed_channels(
    session: &CreativeSession,
    work: &WorkState,
    targets: &[CaptureTarget],
) -> SignalPath {
    let channels = targets
        .iter()
        .filter_map(|target| match target {
            CaptureTarget::Track { id } => Some(SignalTarget::Track(id.clone())),
            CaptureTarget::TrackSource { .. }
            | CaptureTarget::Bus { .. }
            | CaptureTarget::Master
            | CaptureTarget::EffectInput { .. }
            | CaptureTarget::EffectOutput { .. } => None,
        })
        .chain([SignalTarget::Master])
        .collect::<Vec<_>>();
    signal_path(session, work, &channels)
}

/// Expands and validates every requested observation point.
///
/// # Errors
/// Returns an error when nothing is captured, a request repeats an output, or an output does not
/// exist or carries no signal in this render.
pub(super) fn resolve_capture(
    session: &CreativeSession,
    work: &WorkState,
    params: &RenderCaptureParams,
) -> Result<ResolvedCapture, String> {
    let arrangement = &session.arrangement;
    let mut targets = Vec::new();
    if params.all_tracks {
        if params
            .targets
            .iter()
            .any(|target| matches!(target, CaptureTarget::Track { .. }))
        {
            return Err("allTracks already includes every Track output".into());
        }
        targets.extend(arrangement.tracks.iter().map(|track| CaptureTarget::Track {
            id: track.id.clone(),
        }));
    }
    if params.all_buses {
        if params
            .targets
            .iter()
            .any(|target| matches!(target, CaptureTarget::Bus { .. }))
        {
            return Err("allBuses already includes every Bus output".into());
        }
        targets.extend(
            arrangement
                .mixer
                .buses
                .iter()
                .map(|bus| CaptureTarget::Bus { id: bus.id.clone() }),
        );
    }
    targets.extend(params.targets.iter().cloned());
    if targets.is_empty() {
        return Err("capture requires at least one target".into());
    }

    let processed = processed_channels(session, work, &targets);
    let mut seen = BTreeSet::new();
    for target in &targets {
        if !seen.insert(target) {
            return Err("capture targets must be unique".into());
        }
        validate_target(arrangement, &processed, target)?;
    }
    let gain_reductions = resolve_gain_reductions(arrangement, &processed, params)?;
    Ok(ResolvedCapture {
        targets,
        gain_reductions,
    })
}

fn validate_target(
    arrangement: &Arrangement,
    processed: &SignalPath,
    target: &CaptureTarget,
) -> Result<(), String> {
    match target {
        CaptureTarget::Track { id } => require_track(arrangement, id),
        CaptureTarget::TrackSource { id } => {
            require_track(arrangement, id)?;
            require_processed(
                arrangement,
                processed,
                EffectOwner::Track { id: id.clone() },
            )
        }
        CaptureTarget::Bus { id } => {
            if arrangement.mixer.buses.iter().any(|bus| bus.id == *id) {
                Ok(())
            } else {
                Err(format!(
                    "capture Bus '{id}' does not exist; Bus IDs are in mixer get"
                ))
            }
        }
        CaptureTarget::Master => Ok(()),
        CaptureTarget::EffectInput { device_id } | CaptureTarget::EffectOutput { device_id } => {
            let (owner, _) = find_effect(arrangement, device_id)?;
            require_processed(arrangement, processed, owner)
        }
    }
}

fn require_track(arrangement: &Arrangement, id: &TrackId) -> Result<(), String> {
    if arrangement.tracks.iter().any(|track| track.id == *id) {
        Ok(())
    } else {
        Err(format!("capture Track '{id}' does not exist"))
    }
}

fn resolve_gain_reductions(
    arrangement: &Arrangement,
    processed: &SignalPath,
    params: &RenderCaptureParams,
) -> Result<Vec<DeviceId>, String> {
    if params.all_gain_reductions {
        if !params.gain_reduction.is_empty() {
            return Err(
                "allGainReductions already includes every effect that reports gain reduction"
                    .into(),
            );
        }
        return Ok(arrangement
            .tracks
            .iter()
            .filter(|track| processed.tracks.contains(&track.id))
            .flat_map(|track| &track.effects)
            .chain(
                arrangement
                    .mixer
                    .buses
                    .iter()
                    .filter(|bus| processed.buses.contains(&bus.id))
                    .flat_map(|bus| &bus.effects),
            )
            .chain(&arrangement.mixer.master_effects)
            .filter(|effect| !effect.bypassed && reports_gain_reduction(effect))
            .map(|effect| effect.id.clone())
            .collect());
    }
    let mut seen = BTreeSet::new();
    for id in &params.gain_reduction {
        let (owner, effect) = find_effect(arrangement, id)?;
        if !reports_gain_reduction(effect) {
            return Err(format!("effect '{id}' does not report gain reduction"));
        }
        if effect.bypassed {
            return Err(format!("effect '{id}' is bypassed"));
        }
        if !seen.insert(id) {
            return Err("gain reduction devices must be unique".into());
        }
        require_processed(arrangement, processed, owner)?;
    }
    Ok(params.gain_reduction.clone())
}

fn reports_gain_reduction(effect: &EffectDevice) -> bool {
    effect.as_internal().is_some_and(|internal| {
        InternalEffectCatalog::spec(internal.effect_type).reports_gain_reduction
    })
}

fn find_effect<'a>(
    arrangement: &'a Arrangement,
    device_id: &DeviceId,
) -> Result<(EffectOwner, &'a EffectDevice), String> {
    arrangement
        .device_owner(device_id)
        .zip(arrangement.effect_device(device_id))
        .ok_or_else(|| {
            format!(
                "capture effect '{device_id}' does not exist; Device IDs are in track list and mixer get"
            )
        })
}

fn owner_name<'a>(arrangement: &'a Arrangement, owner: &EffectOwner) -> &'a str {
    match owner {
        EffectOwner::Track { id } => {
            &arrangement
                .tracks
                .iter()
                .find(|track| track.id == *id)
                .expect("the owning Track exists")
                .name
        }
        EffectOwner::Bus { id } => {
            &arrangement
                .mixer
                .buses
                .iter()
                .find(|bus| bus.id == *id)
                .expect("the owning Bus exists")
                .name
        }
        EffectOwner::Master => "Master",
    }
}

/// Names one effect together with the channel that owns it.
pub(super) fn effect_name(
    arrangement: &Arrangement,
    device_id: &DeviceId,
) -> Result<String, String> {
    let (owner, effect) = find_effect(arrangement, device_id)?;
    Ok(format!(
        "{} - {}",
        owner_name(arrangement, &owner),
        effect.name
    ))
}

/// Names one resolved observation point.
pub(super) fn target_name(
    arrangement: &Arrangement,
    target: &CaptureTarget,
) -> Result<String, String> {
    let channel = |owner: EffectOwner| owner_name(arrangement, &owner).to_owned();
    Ok(match target {
        CaptureTarget::Track { id } => channel(EffectOwner::Track { id: id.clone() }),
        CaptureTarget::TrackSource { id } => {
            format!("{} source", channel(EffectOwner::Track { id: id.clone() }))
        }
        CaptureTarget::Bus { id } => channel(EffectOwner::Bus { id: id.clone() }),
        CaptureTarget::Master => channel(EffectOwner::Master),
        CaptureTarget::EffectInput { device_id } => {
            format!("{} input", effect_name(arrangement, device_id)?)
        }
        CaptureTarget::EffectOutput { device_id } => {
            format!("{} output", effect_name(arrangement, device_id)?)
        }
    })
}

/// Kind of the Bus whose own output is captured.
pub(super) fn bus_kind(arrangement: &Arrangement, target: &CaptureTarget) -> Option<MixBusKind> {
    match target {
        CaptureTarget::Bus { id } => arrangement
            .mixer
            .buses
            .iter()
            .find(|bus| bus.id == *id)
            .map(|bus| bus.kind),
        CaptureTarget::Track { .. }
        | CaptureTarget::TrackSource { .. }
        | CaptureTarget::Master
        | CaptureTarget::EffectInput { .. }
        | CaptureTarget::EffectOutput { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{CompressorMode, InternalEffect, InternalEffectType, MixBus, Track};

    fn effect(id: &str, effect_type: InternalEffectType) -> EffectDevice {
        EffectDevice::internal(
            id.try_into().unwrap(),
            InternalEffectCatalog::display_name(effect_type).into(),
            InternalEffect::new(effect_type),
        )
        .unwrap()
    }

    /// Two Tracks and two Buses with a compressor each, and a limiter on the Master. `lead` feeds
    /// `lead-bus`; `other` feeds `other-bus`.
    fn session() -> CreativeSession {
        let mut session = CreativeSession::new(1);
        for name in ["lead", "other"] {
            let bus = format!("{name}-bus");
            let mut track = Track::audio(name.try_into().unwrap(), name.to_uppercase());
            track.output_bus_id = Some(bus.clone());
            track.effects.push(effect(
                &format!("{name}:comp"),
                InternalEffectType::Compressor(CompressorMode::Clean),
            ));
            session.arrangement.tracks.push(track);
            session.arrangement.mixer.buses.push(MixBus {
                effects: vec![effect(
                    &format!("{bus}:comp"),
                    InternalEffectType::Compressor(CompressorMode::Clean),
                )],
                name: bus.to_uppercase(),
                id: bus,
                kind: MixBusKind::Group,
                gain_db: 0.0,
                pan: 0.0,
                pan_law: Default::default(),
            });
        }
        let lead = &mut session.arrangement.tracks[0];
        lead.effects.push(effect("lead:eq", InternalEffectType::Eq));
        let mut bypassed = effect("lead:gate", InternalEffectType::Gate);
        bypassed.bypassed = true;
        lead.effects.push(bypassed);
        session
            .arrangement
            .mixer
            .master_effects
            .push(effect("master:limiter", InternalEffectType::Limiter));
        session
    }

    fn params(request: serde_json::Value) -> RenderCaptureParams {
        serde_json::from_value(request).unwrap()
    }

    #[test]
    fn requests_expand_in_arrangement_order_and_skip_effects_without_signal() {
        // Arrange
        let session = session();
        let mut work = WorkState::for_song(&session);
        work.track_mut(&"lead".try_into().unwrap()).solo = true;

        // Act
        let everything = resolve_capture(
            &session,
            &work,
            &params(serde_json::json!({
                "allTracks": true,
                "allBuses": true,
                "targets": [{"kind": "master"}, {"kind": "effectInput", "deviceId": "lead:gate"}],
            })),
        )
        .unwrap();
        let reductions = resolve_capture(
            &session,
            &work,
            &params(serde_json::json!({
                "targets": [{"kind": "master"}],
                "allGainReductions": true,
            })),
        )
        .unwrap();

        // Assert
        let names = everything
            .targets
            .iter()
            .map(|target| target_name(&session.arrangement, target).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "LEAD",
                "OTHER",
                "LEAD-BUS",
                "OTHER-BUS",
                "Master",
                "LEAD - Gate input"
            ]
        );
        assert_eq!(
            reductions
                .gain_reductions
                .iter()
                .map(DeviceId::as_str)
                .collect::<Vec<_>>(),
            ["lead:comp", "lead-bus:comp", "master:limiter"]
        );
    }

    #[test]
    fn unobservable_and_contradicting_requests_are_rejected() {
        // Arrange: `lead` is the only soloed Track and its Bus is muted.
        let session = session();
        let mut work = WorkState::for_song(&session);
        work.track_mut(&"lead".try_into().unwrap()).solo = true;
        work.bus_mut("lead-bus").muted = true;
        let unprocessed = |name: &str| {
            format!(
                "'{name}' is not processed in this render: it is muted, outside the solo, or has no input"
            )
        };
        let master = serde_json::json!([{"kind": "master"}]);
        let cases = [
            (
                serde_json::json!({}),
                "capture requires at least one target".to_owned(),
            ),
            (
                serde_json::json!({"allTracks": true, "targets": [{"kind": "track", "id": "lead"}]}),
                "allTracks already includes every Track output".to_owned(),
            ),
            (
                serde_json::json!({"allBuses": true, "targets": [{"kind": "bus", "id": "lead-bus"}]}),
                "allBuses already includes every Bus output".to_owned(),
            ),
            (
                serde_json::json!({"targets": [{"kind": "master"}, {"kind": "master"}]}),
                "capture targets must be unique".to_owned(),
            ),
            (
                serde_json::json!({"targets": [{"kind": "trackSource", "id": "gone"}]}),
                "capture Track 'gone' does not exist".to_owned(),
            ),
            (
                serde_json::json!({"targets": [{"kind": "bus", "id": "gone"}]}),
                "capture Bus 'gone' does not exist; Bus IDs are in mixer get".to_owned(),
            ),
            (
                serde_json::json!({"targets": [{"kind": "effectInput", "deviceId": "gone"}]}),
                "capture effect 'gone' does not exist; Device IDs are in track list and mixer get"
                    .to_owned(),
            ),
            (
                serde_json::json!({"targets": [{"kind": "trackSource", "id": "other"}]}),
                unprocessed("OTHER"),
            ),
            (
                serde_json::json!({"targets": [{"kind": "effectOutput", "deviceId": "lead-bus:comp"}]}),
                unprocessed("LEAD-BUS"),
            ),
            (
                serde_json::json!({"targets": master, "gainReduction": ["other:comp"]}),
                unprocessed("OTHER"),
            ),
            (
                serde_json::json!({"targets": master, "gainReduction": ["lead:eq"]}),
                "effect 'lead:eq' does not report gain reduction".to_owned(),
            ),
            (
                serde_json::json!({"targets": master, "gainReduction": ["lead:gate"]}),
                "effect 'lead:gate' is bypassed".to_owned(),
            ),
            (
                serde_json::json!({
                    "targets": master,
                    "gainReduction": ["master:limiter", "master:limiter"],
                }),
                "gain reduction devices must be unique".to_owned(),
            ),
            (
                serde_json::json!({
                    "targets": master,
                    "allGainReductions": true,
                    "gainReduction": ["master:limiter"],
                }),
                "allGainReductions already includes every effect that reports gain reduction"
                    .to_owned(),
            ),
        ];

        for (request, expected) in cases {
            // Act
            let error = resolve_capture(&session, &work, &params(request)).unwrap_err();

            // Assert
            assert_eq!(error, expected);
        }
    }

    #[test]
    fn a_sidechain_source_outside_the_solo_is_observable() {
        // Arrange
        let mut session = session();
        session
            .arrangement
            .mixer
            .sidechain_sends
            .push(riffra_core::SidechainSend {
                id: "sidechain:1".try_into().unwrap(),
                source_track_id: "other".try_into().unwrap(),
                target_device_id: "lead:comp".try_into().unwrap(),
                level_db: 0.0,
                position: Default::default(),
                enabled: true,
            });
        let mut work = WorkState::for_song(&session);
        work.track_mut(&"lead".try_into().unwrap()).solo = true;
        let request = params(serde_json::json!({
            "targets": [{"kind": "trackSource", "id": "other"}],
            "gainReduction": ["lead-bus:comp"],
        }));

        // Act
        let resolved = resolve_capture(&session, &work, &request).unwrap();

        // Assert
        assert_eq!(resolved.targets, request.targets);
        assert_eq!(resolved.gain_reductions, request.gain_reduction);
        assert_eq!(
            resolved.signal_targets(&session.arrangement),
            [
                SignalTarget::Track("other".try_into().unwrap()),
                SignalTarget::Bus("lead-bus".into()),
            ]
        );
    }
}
