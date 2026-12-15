//! Canonical stereo routing, channel controls, and effect ownership.

use super::{Arrangement, PanLaw, TrackKind};
use crate::DomainError;
use crate::domain::ids::{DeviceId, SendId, SidechainSendId, TrackId};
use crate::domain::plugin::{EffectDevice, validate_and_normalize_effects};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use ts_rs::TS;

/// Canonical production routing and effect chains outside timeline Tracks.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Mixer {
    pub master_effects: Vec<EffectDevice>,
    pub buses: Vec<MixBus>,
    pub sends: Vec<Send>,
    pub sidechain_sends: Vec<SidechainSend>,
}

/// Input role of a stereo mixing channel whose output is always Master.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MixBusKind {
    Group,
    Return,
}

/// A stereo channel receiving Track outputs or parallel Sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MixBus {
    pub id: String,
    pub name: String,
    pub kind: MixBusKind,
    pub gain_db: f64,
    pub pan: f64,
    pub pan_law: PanLaw,
    pub effects: Vec<EffectDevice>,
}

/// The Track signal position used by a Send.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum SendPosition {
    PreFader,
    #[default]
    PostFader,
}

/// A parallel Track signal routed to a Return channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Send {
    pub id: SendId,
    pub track_id: TrackId,
    pub return_bus_id: String,
    pub level_db: f64,
    pub position: SendPosition,
    pub enabled: bool,
}

/// A Track signal routed to one effect device's auxiliary sidechain input.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SidechainSend {
    pub id: SidechainSendId,
    pub source_track_id: TrackId,
    pub target_device_id: DeviceId,
    pub level_db: f64,
    pub position: SendPosition,
    pub enabled: bool,
}

/// Partial controls for an existing mixing channel; its input role is immutable.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct MixBusPatch {
    pub name: Option<String>,
    pub gain_db: Option<f64>,
    pub pan: Option<f64>,
    pub pan_law: Option<PanLaw>,
    pub muted: Option<bool>,
    pub solo: Option<bool>,
}

/// Partial controls and destination for an existing Send.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct SendPatch {
    pub return_bus_id: Option<String>,
    pub level_db: Option<f64>,
    pub position: Option<SendPosition>,
    pub enabled: Option<bool>,
}

/// Partial controls and destination for an existing Sidechain Send.
#[derive(Clone, Debug, Default, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
#[ts(optional_fields = nullable)]
pub struct SidechainSendPatch {
    pub target_device_id: Option<DeviceId>,
    pub level_db: Option<f64>,
    pub position: Option<SendPosition>,
    pub enabled: Option<bool>,
}

/// Canonical owner of an ordered effect chain.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    TS,
    schemars::JsonSchema,
)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "camelCase")]
pub enum EffectOwner {
    Track { id: TrackId },
    Bus { id: String },
    Master,
}

pub(super) fn normalize_mix(gain_db: &mut f64, pan: &mut f64) -> Result<(), String> {
    normalize_gain(gain_db)?;
    if !pan.is_finite() {
        return Err("mix pan must be finite".into());
    }
    *pan = pan.clamp(-1.0, 1.0);
    Ok(())
}

pub(crate) fn normalize_gain(gain_db: &mut f64) -> Result<(), String> {
    if !gain_db.is_finite() {
        return Err("mix gain must be finite".into());
    }
    if !((10.0_f64.powf(*gain_db / 20.0)) as f32).is_finite() {
        return Err("mix gain exceeds the audio engine range".into());
    }
    Ok(())
}

/// Returns the edges of one processing-order cycle, as `(source, target, device)`.
///
/// `dependencies` maps a Track to the Tracks that must be processed after it;
/// `sidechain_edges` labels the Sidechain edges with their target device id.
fn find_routing_cycle(
    dependencies: &BTreeMap<TrackId, Vec<TrackId>>,
    sidechain_edges: &BTreeMap<(TrackId, TrackId), DeviceId>,
) -> Option<Vec<(TrackId, TrackId, Option<DeviceId>)>> {
    fn visit(
        node: &TrackId,
        dependencies: &BTreeMap<TrackId, Vec<TrackId>>,
        sidechain_edges: &BTreeMap<(TrackId, TrackId), DeviceId>,
        state: &mut BTreeMap<TrackId, u8>,
        path: &mut Vec<TrackId>,
    ) -> Option<Vec<(TrackId, TrackId, Option<DeviceId>)>> {
        state.insert(node.clone(), 1);
        path.push(node.clone());
        for next in dependencies.get(node).into_iter().flatten() {
            match state.get(next).copied().unwrap_or(0) {
                1 => {
                    let start = path
                        .iter()
                        .position(|id| id == next)
                        .expect("grey track is on the search path");
                    let cycle = path[start..].to_vec();
                    return Some(
                        (0..cycle.len())
                            .map(|index| {
                                let source = cycle[index].clone();
                                let target = cycle[(index + 1) % cycle.len()].clone();
                                let device = sidechain_edges
                                    .get(&(source.clone(), target.clone()))
                                    .cloned();
                                (source, target, device)
                            })
                            .collect(),
                    );
                }
                0 => {
                    if let Some(edges) = visit(next, dependencies, sidechain_edges, state, path) {
                        return Some(edges);
                    }
                }
                _ => {}
            }
        }
        path.pop();
        state.insert(node.clone(), 2);
        None
    }

    let mut state = BTreeMap::new();
    let mut path = Vec::new();
    for node in dependencies.keys() {
        if state.get(node).copied().unwrap_or(0) == 0
            && let Some(edges) = visit(node, dependencies, sidechain_edges, &mut state, &mut path)
        {
            return Some(edges);
        }
    }
    None
}

impl Arrangement {
    /// Resolves the channel owning a globally unique device identity.
    pub fn device_owner(&self, device_id: &DeviceId) -> Option<EffectOwner> {
        if let Some(track) = self.tracks.iter().find(|track| {
            track
                .instrument
                .as_ref()
                .is_some_and(|instrument| instrument.id == *device_id)
                || track.effects.iter().any(|device| device.id == *device_id)
        }) {
            return Some(EffectOwner::Track {
                id: track.id.clone(),
            });
        }
        if let Some(bus) = self
            .mixer
            .buses
            .iter()
            .find(|bus| bus.effects.iter().any(|device| device.id == *device_id))
        {
            return Some(EffectOwner::Bus { id: bus.id.clone() });
        }
        self.mixer
            .master_effects
            .iter()
            .any(|device| device.id == *device_id)
            .then_some(EffectOwner::Master)
    }

    /// Returns one effect device by its globally unique identity.
    pub fn effect_device(&self, device_id: &DeviceId) -> Option<&EffectDevice> {
        self.tracks
            .iter()
            .flat_map(|track| &track.effects)
            .chain(self.mixer.buses.iter().flat_map(|bus| &bus.effects))
            .chain(&self.mixer.master_effects)
            .find(|device| device.id == *device_id)
    }

    /// Resolves a device without changing its canonical state.
    ///
    /// # Errors
    /// Returns an error for an unknown channel or device.
    pub fn device(
        &self,
        owner: &EffectOwner,
        device_id: &DeviceId,
    ) -> Result<crate::DeviceRef<'_>, DomainError> {
        let effects = match owner {
            EffectOwner::Track { id } => {
                let track = self
                    .tracks
                    .iter()
                    .find(|track| track.id == *id)
                    .ok_or_else(|| DomainError::UnknownTrack(id.to_string()))?;
                if let Some(instrument) = track
                    .instrument
                    .as_ref()
                    .filter(|device| device.id == *device_id)
                {
                    return Ok(crate::DeviceRef::Instrument(instrument));
                }
                &track.effects
            }
            EffectOwner::Bus { id } => {
                &self
                    .mixer
                    .buses
                    .iter()
                    .find(|bus| bus.id == *id)
                    .ok_or_else(|| DomainError::UnknownMixBus(id.clone()))?
                    .effects
            }
            EffectOwner::Master => &self.mixer.master_effects,
        };
        effects
            .iter()
            .find(|effect| effect.id == *device_id)
            .map(crate::DeviceRef::Effect)
            .ok_or_else(|| DomainError::UnknownDevice {
                owner: owner.clone(),
                device_id: device_id.to_string(),
            })
    }

    pub(crate) fn effects_mut(
        &mut self,
        owner: &EffectOwner,
    ) -> Result<&mut Vec<EffectDevice>, DomainError> {
        match owner {
            EffectOwner::Track { id } => self
                .tracks
                .iter_mut()
                .find(|track| track.id == *id)
                .map(|track| &mut track.effects)
                .ok_or_else(|| DomainError::UnknownTrack(id.to_string())),
            EffectOwner::Bus { id } => self
                .mixer
                .buses
                .iter_mut()
                .find(|bus| bus.id == *id)
                .map(|bus| &mut bus.effects)
                .ok_or_else(|| DomainError::UnknownMixBus(id.clone())),
            EffectOwner::Master => Ok(&mut self.mixer.master_effects),
        }
    }

    pub(super) fn validate_mixer(&mut self) -> Result<(), String> {
        let mut channel_ids: HashSet<String> = self
            .tracks
            .iter()
            .map(|track| track.id.to_string())
            .collect();
        for bus in &mut self.mixer.buses {
            if bus.id.trim().is_empty()
                || bus.name.trim().is_empty()
                || !channel_ids.insert(bus.id.clone())
            {
                return Err("mix channels require unique ids and non-empty names".into());
            }
            bus.name = bus.name.trim().to_owned();
            normalize_mix(&mut bus.gain_db, &mut bus.pan)?;
            validate_and_normalize_effects(&mut bus.effects)?;
        }
        validate_and_normalize_effects(&mut self.mixer.master_effects)?;
        for track in &self.tracks {
            if let Some(id) = &track.output_bus_id
                && !self
                    .mixer
                    .buses
                    .iter()
                    .any(|bus| bus.id == *id && bus.kind == MixBusKind::Group)
            {
                return Err(format!(
                    "track '{}' output must reference an existing group: '{id}'",
                    track.id
                ));
            }
        }
        let mut send_ids = HashSet::new();
        let mut routes = HashSet::new();
        for send in &mut self.mixer.sends {
            if send.id.as_str().trim().is_empty()
                || !send_ids.insert(send.id.clone())
                || channel_ids.contains(send.id.as_str())
            {
                return Err("send ids must be non-empty and unique".into());
            }
            send.id.validate().map_err(|error| error.to_string())?;
            if !self.tracks.iter().any(|track| track.id == send.track_id) {
                return Err(format!(
                    "send '{}' source track '{}' does not exist",
                    send.id, send.track_id
                ));
            }
            if !self
                .mixer
                .buses
                .iter()
                .any(|bus| bus.id == send.return_bus_id && bus.kind == MixBusKind::Return)
            {
                return Err(format!(
                    "send '{}' destination must reference an existing return: '{}'",
                    send.id, send.return_bus_id
                ));
            }
            if !routes.insert((&send.track_id, &send.return_bus_id)) {
                return Err("a track can send to a return only once".into());
            }
            normalize_gain(&mut send.level_db)?;
        }
        let mut sidechain_send_ids = HashSet::new();
        let mut sidechain_routes = HashSet::new();
        for send in &self.mixer.sidechain_sends {
            if send.id.as_str().trim().is_empty()
                || !sidechain_send_ids.insert(&send.id)
                || channel_ids.contains(send.id.as_str())
                || self
                    .mixer
                    .sends
                    .iter()
                    .any(|existing| existing.id.as_str() == send.id.as_str())
            {
                return Err("sidechain send ids must be non-empty and unique".into());
            }
            send.id.validate().map_err(|error| error.to_string())?;
            if !self
                .tracks
                .iter()
                .any(|track| track.id == send.source_track_id)
            {
                return Err(format!(
                    "sidechain send '{}' source track '{}' does not exist",
                    send.id, send.source_track_id
                ));
            }
            if self.tracks.iter().any(|track| {
                track
                    .instrument
                    .as_ref()
                    .is_some_and(|instrument| instrument.id == send.target_device_id)
            }) {
                return Err(format!(
                    "sidechain send '{}' target '{}' is an instrument device",
                    send.id, send.target_device_id
                ));
            }
            match self.device_owner(&send.target_device_id) {
                None => {
                    return Err(format!(
                        "sidechain send '{}' target device '{}' does not exist",
                        send.id, send.target_device_id
                    ));
                }
                Some(EffectOwner::Track { id }) if id == send.source_track_id => {
                    return Err(format!(
                        "sidechain send '{}' cannot target a device owned by its source track",
                        send.id
                    ));
                }
                Some(_) => {
                    if let Some(effect) = self.effect_device(&send.target_device_id)
                        && let Some(internal) = effect.as_internal()
                        && !crate::InternalEffectCatalog::supports_sidechain(internal.effect_type)
                    {
                        return Err(format!(
                            "sidechain send '{}' target '{}' does not accept a sidechain input",
                            send.id, send.target_device_id
                        ));
                    }
                }
            }
            if !sidechain_routes.insert((&send.source_track_id, &send.target_device_id)) {
                return Err("a track can sidechain to the same device only once".into());
            }
        }
        for send in &mut self.mixer.sidechain_sends {
            normalize_gain(&mut send.level_db)?;
        }
        for track in &self.tracks {
            if track.external_audio_source_track_ids.is_empty() {
                continue;
            }
            if track.kind != TrackKind::Instrument {
                return Err(format!(
                    "invalid external audio route for track '{}'",
                    track.name
                ));
            }
            let mut sources = HashSet::new();
            for source in &track.external_audio_source_track_ids {
                if !sources.insert(source)
                    || !self.tracks.iter().any(|candidate| candidate.id == *source)
                {
                    return Err(format!(
                        "invalid or duplicate external audio source '{source}'"
                    ));
                }
            }
        }
        let mut dependencies: BTreeMap<TrackId, Vec<TrackId>> = BTreeMap::new();
        let mut sidechain_edges: BTreeMap<(TrackId, TrackId), DeviceId> = BTreeMap::new();
        for track in &self.tracks {
            dependencies.entry(track.id.clone()).or_default();
            for source in &track.external_audio_source_track_ids {
                dependencies
                    .entry(source.clone())
                    .or_default()
                    .push(track.id.clone());
            }
        }
        for send in self
            .mixer
            .sidechain_sends
            .iter()
            .filter(|send| send.enabled)
        {
            if let Some(EffectOwner::Track { id }) = self.device_owner(&send.target_device_id) {
                dependencies
                    .entry(send.source_track_id.clone())
                    .or_default()
                    .push(id.clone());
                sidechain_edges.insert(
                    (send.source_track_id.clone(), id),
                    send.target_device_id.clone(),
                );
            }
        }
        if let Some(edges) = find_routing_cycle(&dependencies, &sidechain_edges) {
            let mut track_ids = Vec::new();
            let mut device_ids = Vec::new();
            for (source, target, device) in edges {
                for id in [source, target] {
                    if !track_ids.contains(&id) {
                        track_ids.push(id);
                    }
                }
                if let Some(device) = device
                    && !device_ids.contains(&device)
                {
                    device_ids.push(device);
                }
            }
            let track_ids = track_ids
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let device_ids = device_ids
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "audio routing creates a cycle involving tracks [{track_ids}] and devices [{device_ids}]"
            ));
        }
        let mut device_ids = HashSet::new();
        for track in &self.tracks {
            if let Some(instrument) = &track.instrument
                && !device_ids.insert(&instrument.id)
            {
                return Err(format!("device id '{}' is duplicated", instrument.id));
            }
        }
        for effect in self
            .tracks
            .iter()
            .flat_map(|track| &track.effects)
            .chain(self.mixer.buses.iter().flat_map(|bus| &bus.effects))
            .chain(&self.mixer.master_effects)
        {
            if !device_ids.insert(&effect.id) {
                return Err(format!("device id '{}' is duplicated", effect.id));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{device_id, send_id, sidechain_send_id, track_id};
    use crate::{CreativeSession, Track};

    #[test]
    fn normalization_rejects_invalid_routes_and_device_identity_across_channels() {
        // Arrange
        let mut valid = CreativeSession::new(1);
        let mut track = Track::audio(track_id("track:source"), "Source".into());
        track.output_bus_id = Some("bus:group".into());
        track.effects.push(
            EffectDevice::new(
                device_id("device:track"),
                "Track FX".into(),
                "C:/Fx.vst3".into(),
            )
            .unwrap(),
        );
        valid.arrangement.tracks.push(track);
        for (id, kind) in [
            ("bus:group", MixBusKind::Group),
            ("bus:return", MixBusKind::Return),
        ] {
            valid.arrangement.mixer.buses.push(MixBus {
                id: id.into(),
                name: id.into(),
                kind,
                gain_db: 0.0,
                pan: 0.0,
                pan_law: PanLaw::default(),
                effects: Vec::new(),
            });
        }
        valid.arrangement.mixer.sends.push(Send {
            id: send_id("send:source"),
            track_id: track_id("track:source"),
            return_bus_id: "bus:return".into(),
            level_db: -6.0,
            position: SendPosition::PostFader,
            enabled: true,
        });
        let mut target = Track::audio(track_id("track:target"), "Target".into());
        target.effects.push(
            EffectDevice::new(
                device_id("device:target"),
                "Target FX".into(),
                "C:/Target.vst3".into(),
            )
            .unwrap(),
        );
        valid.arrangement.tracks.push(target);
        let mut instrument = Track::instrument(track_id("track:instrument"), "Synth".into());
        instrument.instrument = Some(
            crate::TrackInstrument::vst3(
                device_id("device:instrument"),
                "Synth".into(),
                "C:/Synth.vst3".into(),
            )
            .unwrap(),
        );
        valid.arrangement.tracks.push(instrument);
        valid.arrangement.mixer.sidechain_sends.push(SidechainSend {
            id: sidechain_send_id("sidechain:source"),
            source_track_id: track_id("track:source"),
            target_device_id: device_id("device:target"),
            level_db: -12.0,
            position: SendPosition::PostFader,
            enabled: true,
        });
        let valid = valid.validate_and_normalize().unwrap();

        let invalid_edits: Vec<fn(&mut Arrangement)> = vec![
            |a| a.tracks[0].output_bus_id = Some("missing".into()),
            |a| a.tracks[0].output_bus_id = Some("bus:return".into()),
            |a| a.mixer.sends[0].track_id = track_id("missing"),
            |a| a.mixer.sends[0].return_bus_id = "bus:group".into(),
            |a| a.mixer.sends[0].return_bus_id = "missing".into(),
            |a| {
                a.mixer.sends.push(Send {
                    id: send_id("send:duplicate"),
                    ..a.mixer.sends[0].clone()
                })
            },
            |a| a.mixer.buses[0].id = a.tracks[0].id.to_string(),
            |a| a.mixer.sends[0].id = send_id(a.mixer.buses[0].id.as_str()),
            |a| a.mixer.buses[0].gain_db = f64::INFINITY,
            |a| a.mixer.buses[0].pan = f64::NAN,
            |a| a.mixer.sends[0].level_db = f64::NEG_INFINITY,
            |a| a.mixer.master_effects.push(a.tracks[0].effects[0].clone()),
            |a| {
                a.mixer.buses[0]
                    .effects
                    .push(a.tracks[0].effects[0].clone())
            },
            |a| a.mixer.sidechain_sends[0].source_track_id = track_id("missing"),
            |a| a.mixer.sidechain_sends[0].target_device_id = device_id("missing"),
            |a| {
                a.mixer.sidechain_sends[0].target_device_id =
                    a.tracks[2].instrument.as_ref().unwrap().id.clone()
            },
            |a| a.mixer.sidechain_sends[0].target_device_id = a.tracks[0].effects[0].id.clone(),
            |a| a.mixer.sidechain_sends[0].id = sidechain_send_id(a.mixer.sends[0].id.as_str()),
            |a| a.mixer.sidechain_sends[0].level_db = f64::NAN,
            |a| {
                a.mixer.sidechain_sends.push(SidechainSend {
                    id: sidechain_send_id("sidechain:duplicate"),
                    ..a.mixer.sidechain_sends[0].clone()
                })
            },
        ];

        for edit in invalid_edits {
            let mut session = valid.clone();
            // Act
            edit(&mut session.arrangement);
            let result = session.validate_and_normalize();
            // Assert
            assert!(result.is_err());
        }
    }

    #[test]
    fn sidechain_sends_require_a_native_effect_that_accepts_them() {
        // Arrange
        let mut session = CreativeSession::new(1);
        session
            .arrangement
            .tracks
            .push(Track::audio(track_id("track:source"), "Source".into()));
        let mut target = Track::audio(track_id("track:target"), "Target".into());
        target.effects.push(native_effect(
            "device:compressor",
            crate::InternalEffectType::Compressor(crate::CompressorMode::Clean),
        ));
        session.arrangement.tracks.push(target);
        session
            .arrangement
            .mixer
            .sidechain_sends
            .push(SidechainSend {
                id: sidechain_send_id("sidechain:source"),
                source_track_id: track_id("track:source"),
                target_device_id: device_id("device:compressor"),
                level_db: -6.0,
                position: SendPosition::PreFader,
                enabled: true,
            });

        // Act / Assert
        session.clone().validate_and_normalize().unwrap();
        for effect_type in [
            crate::InternalEffectType::Eq,
            crate::InternalEffectType::Utility,
        ] {
            let mut rejected = session.clone();
            rejected.arrangement.tracks[1].effects[0] =
                native_effect("device:compressor", effect_type);
            assert!(
                rejected
                    .validate_and_normalize()
                    .unwrap_err()
                    .contains("does not accept a sidechain input")
            );
        }
    }

    fn native_effect(id: &str, effect_type: crate::InternalEffectType) -> EffectDevice {
        EffectDevice::internal(
            device_id(id),
            crate::InternalEffectCatalog::display_name(effect_type).into(),
            crate::InternalEffect::new(effect_type),
        )
        .unwrap()
    }

    #[test]
    fn routing_cycles_across_sidechain_and_external_audio_are_rejected() {
        // Arrange
        let mut session = CreativeSession::new(1);
        let mut consumer = Track::instrument(track_id("track:consumer"), "Consumer".into());
        consumer.external_audio_source_track_ids = vec![track_id("track:supply")];
        session.arrangement.tracks.push(consumer);
        let mut supply = Track::audio(track_id("track:supply"), "Supply".into());
        supply.effects.push(
            EffectDevice::new(
                device_id("device:supply"),
                "Compressor".into(),
                "C:/Comp.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(supply);
        session
            .arrangement
            .mixer
            .sidechain_sends
            .push(SidechainSend {
                id: sidechain_send_id("sidechain:consumer"),
                source_track_id: track_id("track:consumer"),
                target_device_id: device_id("device:supply"),
                level_db: 0.0,
                position: SendPosition::PreFader,
                enabled: true,
            });

        // Act
        let error = session.clone().validate_and_normalize().unwrap_err();

        // Assert
        assert!(error.contains("cycle"));
        assert!(error.contains("track:consumer") && error.contains("track:supply"));
        assert!(error.contains("device:supply"));
        let mut disabled = session.clone();
        disabled.arrangement.mixer.sidechain_sends[0].enabled = false;
        disabled.validate_and_normalize().unwrap();
        let mut cleared = session.clone();
        cleared.arrangement.tracks[0]
            .external_audio_source_track_ids
            .clear();
        cleared.validate_and_normalize().unwrap();
    }
}
