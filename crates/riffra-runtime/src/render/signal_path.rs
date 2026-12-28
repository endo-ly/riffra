//! Channels a render has to process to produce its outputs.

use riffra_core::{Arrangement, CreativeSession, EffectOwner, MixBus, Track, TrackId, WorkState};
use std::{collections::BTreeSet, mem};

/// Channel whose processed signal a render needs.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SignalTarget {
    Track(TrackId),
    Bus(String),
    Master,
}

impl From<EffectOwner> for SignalTarget {
    fn from(owner: EffectOwner) -> Self {
        match owner {
            EffectOwner::Track { id } => Self::Track(id),
            EffectOwner::Bus { id } => Self::Bus(id),
            EffectOwner::Master => Self::Master,
        }
    }
}

/// Channels whose instruments and effects a render executes.
#[derive(Debug, Default)]
pub(super) struct SignalPath {
    pub(super) tracks: BTreeSet<TrackId>,
    pub(super) buses: BTreeSet<String>,
    pub(super) master: bool,
}

impl SignalPath {
    /// Whether the channel is processed.
    pub(super) fn contains(&self, channel: &SignalTarget) -> bool {
        match channel {
            SignalTarget::Track(id) => self.tracks.contains(id),
            SignalTarget::Bus(id) => self.buses.contains(id),
            SignalTarget::Master => self.master,
        }
    }

    fn insert(&mut self, channel: &SignalTarget) -> bool {
        match channel {
            SignalTarget::Track(id) => self.tracks.insert(id.clone()),
            SignalTarget::Bus(id) => self.buses.insert(id.clone()),
            SignalTarget::Master => !mem::replace(&mut self.master, true),
        }
    }
}

/// Mute and solo applied to the routes between channels.
struct Routing<'a> {
    arrangement: &'a Arrangement,
    work: &'a WorkState,
    has_solo: bool,
}

impl<'a> Routing<'a> {
    fn new(arrangement: &'a Arrangement, work: &'a WorkState) -> Self {
        let has_solo = arrangement
            .tracks
            .iter()
            .any(|track| work.track(&track.id).solo)
            || arrangement
                .mixer
                .buses
                .iter()
                .any(|bus| work.bus(&bus.id).solo);
        Self {
            arrangement,
            work,
            has_solo,
        }
    }

    /// Whether a route out of `track` carries signal to the Bus it enters, or to Master.
    fn passes(&self, track: &Track, bus: Option<&str>) -> bool {
        let track_work = self.work.track(&track.id);
        !track_work.muted
            && (!self.has_solo
                || track_work.solo
                || bus.is_some_and(|bus_id| self.work.bus(bus_id).solo))
    }

    fn feeds_bus(&self, track: &Track, bus: &MixBus) -> bool {
        let routed = track.output_bus_id.as_ref() == Some(&bus.id)
            || self.arrangement.mixer.sends.iter().any(|send| {
                send.enabled && send.track_id == track.id && send.return_bus_id == bus.id
            });
        routed && self.passes(track, Some(&bus.id))
    }

    /// Whether the Bus outputs signal. A muted Bus and a Bus without input are silent.
    fn bus_is_heard(&self, bus: &MixBus) -> bool {
        !self.work.bus(&bus.id).muted
            && self
                .arrangement
                .tracks
                .iter()
                .any(|track| self.feeds_bus(track, bus))
    }

    /// Channels whose signal enters `channel` directly.
    fn inputs(&self, channel: &SignalTarget) -> Vec<SignalTarget> {
        let tracks = &self.arrangement.tracks;
        let buses = &self.arrangement.mixer.buses;
        let mut inputs = match channel {
            SignalTarget::Track(id) => tracks
                .iter()
                .filter(|track| track.id == *id)
                .flat_map(|track| &track.external_audio_source_track_ids)
                .cloned()
                .map(SignalTarget::Track)
                .collect::<Vec<_>>(),
            SignalTarget::Bus(id) => buses
                .iter()
                .filter(|bus| bus.id == *id)
                .flat_map(|bus| {
                    tracks
                        .iter()
                        .filter(move |track| self.feeds_bus(track, bus))
                })
                .map(|track| SignalTarget::Track(track.id.clone()))
                .collect(),
            SignalTarget::Master => tracks
                .iter()
                .filter(|track| track.output_bus_id.is_none() && self.passes(track, None))
                .map(|track| SignalTarget::Track(track.id.clone()))
                .chain(buses.iter().map(|bus| SignalTarget::Bus(bus.id.clone())))
                .collect(),
        };
        inputs.extend(
            self.arrangement
                .mixer
                .sidechain_sends
                .iter()
                .filter(|send| {
                    send.enabled
                        && !self.work.track(&send.source_track_id).muted
                        && self
                            .arrangement
                            .device_owner(&send.target_device_id)
                            .is_some_and(|owner| SignalTarget::from(owner) == *channel)
                })
                .map(|send| SignalTarget::Track(send.source_track_id.clone())),
        );
        inputs
    }
}

/// Channels that contribute to at least one target. A Track target is processed even when it is
/// muted or outside the solo; a Bus that outputs only silence is left out.
pub(super) fn signal_path(
    session: &CreativeSession,
    work: &WorkState,
    targets: &[SignalTarget],
) -> SignalPath {
    let arrangement = &session.arrangement;
    let routing = Routing::new(arrangement, work);
    let mut path = SignalPath::default();
    let mut pending = targets.to_vec();
    while let Some(channel) = pending.pop() {
        if let SignalTarget::Bus(id) = &channel
            && !arrangement
                .mixer
                .buses
                .iter()
                .any(|bus| bus.id == *id && routing.bus_is_heard(bus))
        {
            continue;
        }
        if path.insert(&channel) {
            pending.extend(routing.inputs(&channel));
        }
    }
    path
}

/// Removes everything outside `path` from the session a render executes. Tracks and Buses stay as
/// empty channels so references to their IDs remain valid.
///
/// A Sidechain Send into a processed effect stays even when its source is muted: without the
/// connection the effect would detect its own input instead of silence.
pub(super) fn restrict_to_path(session: &mut CreativeSession, path: &SignalPath) {
    let arrangement = &mut session.arrangement;
    for track in &mut arrangement.tracks {
        if !path.tracks.contains(&track.id) {
            track.instrument = None;
            track.effects.clear();
        }
    }
    arrangement
        .audio_clips
        .retain(|clip| path.tracks.contains(&clip.track_id));
    arrangement
        .midi_clips
        .retain(|clip| path.tracks.contains(&clip.track_id));

    let mixer = &mut arrangement.mixer;
    for bus in &mut mixer.buses {
        if !path.buses.contains(&bus.id) {
            bus.effects.clear();
        }
    }
    if !path.master {
        mixer.master_effects.clear();
    }
    mixer.sends.retain(|send| {
        path.tracks.contains(&send.track_id) && path.buses.contains(&send.return_bus_id)
    });
    let sidechain_sends = mem::take(&mut mixer.sidechain_sends)
        .into_iter()
        .filter(|send| arrangement.effect_device(&send.target_device_id).is_some())
        .collect();
    arrangement.mixer.sidechain_sends = sidechain_sends;

    let lanes = mem::take(&mut arrangement.automation_lanes)
        .into_iter()
        .filter(|lane| arrangement.has_automation_target(&lane.target))
        .collect();
    arrangement.automation_lanes = lanes;
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{
        AutomationInterpolation, AutomationLane, AutomationTarget, EffectDevice, InternalEffect,
        InternalEffectType, MixBusKind, Send, SidechainSend,
    };

    fn gate(id: &str) -> EffectDevice {
        EffectDevice::internal(
            id.try_into().unwrap(),
            "Gate".into(),
            InternalEffect::new(InternalEffectType::Gate),
        )
        .unwrap()
    }

    /// `drums` plays into `group`, `lead` and `pad` play into Master, and `pad` also sends to
    /// `return`. Every channel has a gate; `key:<channel>` keys it through a Sidechain Send.
    fn session() -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let arrangement = &mut session.arrangement;
        for id in [
            "drums",
            "lead",
            "pad",
            "key:lead",
            "key:group",
            "key:return",
            "key:master",
        ] {
            let mut track = Track::audio(id.try_into().unwrap(), id.into());
            track.effects.push(gate(&format!("{id}:gate")));
            arrangement.tracks.push(track);
        }
        arrangement.tracks[0].output_bus_id = Some("group".into());
        for (id, kind) in [
            ("group", MixBusKind::Group),
            ("return", MixBusKind::Return),
            ("keys", MixBusKind::Group),
        ] {
            arrangement.mixer.buses.push(MixBus {
                id: id.into(),
                name: id.into(),
                kind,
                gain_db: 0.0,
                pan: 0.0,
                pan_law: Default::default(),
                effects: vec![gate(&format!("{id}:gate"))],
            });
        }
        for track in &mut arrangement.tracks[3..] {
            track.output_bus_id = Some("keys".into());
        }
        arrangement.mixer.master_effects.push(gate("master:gate"));
        arrangement.mixer.sends.push(Send {
            id: "send:pad".try_into().unwrap(),
            track_id: "pad".try_into().unwrap(),
            return_bus_id: "return".into(),
            level_db: 0.0,
            position: Default::default(),
            enabled: true,
        });
        arrangement.mixer.sidechain_sends = ["lead", "group", "return", "master"]
            .map(|channel| SidechainSend {
                id: format!("sidechain:{channel}").try_into().unwrap(),
                source_track_id: format!("key:{channel}").try_into().unwrap(),
                target_device_id: format!("{channel}:gate").try_into().unwrap(),
                level_db: 0.0,
                position: Default::default(),
                enabled: true,
            })
            .into();
        session
    }

    fn track(id: &str) -> SignalTarget {
        SignalTarget::Track(id.try_into().unwrap())
    }

    fn bus(id: &str) -> SignalTarget {
        SignalTarget::Bus(id.into())
    }

    #[test]
    fn each_target_pulls_only_the_channels_that_reach_it() {
        // Arrange
        let mut session = session();
        session.arrangement.tracks[1].external_audio_source_track_ids =
            vec!["pad".try_into().unwrap()];
        let mut solo = WorkState::for_song(&session);
        solo.track_mut(&"drums".try_into().unwrap()).solo = true;
        let mut return_solo = WorkState::for_song(&session);
        return_solo.bus_mut("return").solo = true;
        let mut muted = WorkState::for_song(&session);
        muted.bus_mut("group").muted = true;
        for id in ["pad", "key:lead", "key:master"] {
            muted.track_mut(&id.try_into().unwrap()).muted = true;
        }
        type Case<'a> = (
            &'a WorkState,
            SignalTarget,
            &'a [&'a str],
            &'a [&'a str],
            bool,
        );
        let open = WorkState::for_song(&session);
        let cases: [Case; 10] = [
            (
                &open,
                track("lead"),
                &["key:lead", "lead", "pad"],
                &[],
                false,
            ),
            (
                &open,
                bus("group"),
                &["drums", "key:group"],
                &["group"],
                false,
            ),
            (
                &open,
                bus("return"),
                &["key:return", "pad"],
                &["return"],
                false,
            ),
            (
                &open,
                SignalTarget::Master,
                &[
                    "drums",
                    "key:group",
                    "key:lead",
                    "key:master",
                    "key:return",
                    "lead",
                    "pad",
                ],
                &["group", "keys", "return"],
                true,
            ),
            (
                &solo,
                SignalTarget::Master,
                &["drums", "key:group", "key:master"],
                &["group"],
                true,
            ),
            (&solo, track("pad"), &["pad"], &[], false),
            (
                &return_solo,
                SignalTarget::Master,
                &["key:master", "key:return", "pad"],
                &["return"],
                true,
            ),
            (&muted, track("lead"), &["lead", "pad"], &[], false),
            (&muted, bus("group"), &[], &[], false),
            (
                &muted,
                SignalTarget::Master,
                &["key:group", "key:return", "lead", "pad"],
                &["keys"],
                true,
            ),
        ];

        for (work, target, tracks, buses, master) in cases {
            // Act
            let path = signal_path(&session, work, std::slice::from_ref(&target));

            // Assert
            assert_eq!(
                path.tracks.iter().map(TrackId::as_str).collect::<Vec<_>>(),
                tracks,
                "{target:?}"
            );
            assert_eq!(path.buses.iter().collect::<Vec<_>>(), buses, "{target:?}");
            assert_eq!(path.master, master, "{target:?}");
        }
    }

    #[test]
    fn restriction_drops_outside_devices_with_their_routes_and_automation() {
        // Arrange: the source keying `lead` is muted.
        let mut session = session();
        let device = |id: &str| AutomationTarget::DeviceParameter {
            device_id: id.try_into().unwrap(),
            parameter_id: "threshold_db".into(),
        };
        let sidechain = |id: &str| AutomationTarget::SidechainSendLevel {
            sidechain_send_id: id.try_into().unwrap(),
        };
        let kept = [
            device("lead:gate"),
            sidechain("sidechain:lead"),
            AutomationTarget::MasterGain,
        ];
        session.arrangement.automation_lanes = kept
            .iter()
            .cloned()
            .chain([
                device("pad:gate"),
                device("return:gate"),
                device("master:gate"),
                sidechain("sidechain:group"),
                AutomationTarget::SendLevel {
                    send_id: "send:pad".try_into().unwrap(),
                },
            ])
            .enumerate()
            .map(|(index, target)| AutomationLane {
                id: format!("lane:{index}").try_into().unwrap(),
                target,
                interpolation: AutomationInterpolation::Linear,
                points: Vec::new(),
            })
            .collect();
        let mut work = WorkState::for_song(&session);
        work.track_mut(&"key:lead".try_into().unwrap()).muted = true;
        let path = signal_path(&session, &work, &[track("lead")]);

        // Act
        restrict_to_path(&mut session, &path);

        // Assert
        let arrangement = &session.arrangement;
        assert_eq!(arrangement.tracks.len(), 7);
        assert_eq!(arrangement.mixer.buses.len(), 3);
        for track in &arrangement.tracks {
            assert_eq!(track.effects.is_empty(), track.id.as_str() != "lead");
        }
        assert!(
            arrangement
                .mixer
                .buses
                .iter()
                .all(|bus| bus.effects.is_empty())
        );
        assert!(arrangement.mixer.master_effects.is_empty());
        assert!(arrangement.mixer.sends.is_empty());
        assert_eq!(arrangement.mixer.sidechain_sends.len(), 1);
        assert_eq!(
            arrangement.mixer.sidechain_sends[0].id.as_str(),
            "sidechain:lead"
        );
        assert_eq!(
            arrangement
                .automation_lanes
                .iter()
                .map(|lane| lane.target.clone())
                .collect::<Vec<_>>(),
            kept
        );
    }
}
