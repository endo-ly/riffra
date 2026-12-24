use crate::domain::ids::{AutomationLaneId, DeviceId, SendId, SidechainSendId, TrackId};
use crate::domain::timeline::{ProjectTimebase, TimelineTick};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use ts_rs::TS;

pub(super) const MAX_AUTOMATION_LANES: usize = 16_384;

/// Lowest level the audio engine distinguishes.
const SILENCE_DB: f64 = -1000.0;

/// A Track mix parameter controlled on the Arrangement timeline.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum TrackMixParameter {
    Volume,
    Pan,
}

/// A Bus fader parameter controlled on the Arrangement timeline.
#[derive(
    Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum BusMixParameter {
    Gain,
    Pan,
}

/// Stable identity of a parameter controlled by a timeline lane.
#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(
    deny_unknown_fields,
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
#[ts(rename_all_fields = "camelCase")]
pub enum AutomationTarget {
    TrackMix {
        track_id: TrackId,
        parameter: TrackMixParameter,
    },
    BusMix {
        bus_id: String,
        parameter: BusMixParameter,
    },
    MasterGain,
    SendLevel {
        send_id: SendId,
    },
    SidechainSendLevel {
        sidechain_send_id: SidechainSendId,
    },
    DeviceParameter {
        device_id: DeviceId,
        parameter_id: String,
    },
}

/// Evaluation between adjacent points in musical time.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AutomationInterpolation {
    Linear,
    Step,
    #[serde(rename = "linearAmplitude")]
    LinearAmplitude {
        #[serde(rename = "durationSeconds")]
        #[ts(rename = "durationSeconds")]
        duration_seconds: f64,
    },
}

impl AutomationTarget {
    /// Inclusive value range in dB, pan units, or normalized plugin units.
    pub fn value_range(&self) -> (f64, f64) {
        match self {
            Self::TrackMix {
                parameter: TrackMixParameter::Pan,
                ..
            }
            | Self::BusMix {
                parameter: BusMixParameter::Pan,
                ..
            } => (-1.0, 1.0),
            Self::MasterGain => (-90.0, 0.0),
            Self::DeviceParameter { .. } => (0.0, 1.0),
            Self::TrackMix {
                parameter: TrackMixParameter::Volume,
                ..
            } => (-f64::MAX, 20.0 * f64::from(f32::MAX).log10()),
            _ => (-90.0, 24.0),
        }
    }

    pub(crate) fn is_on_track(
        &self,
        track: &super::Track,
        sends: &[super::Send],
        sidechain_sends: &[super::SidechainSend],
    ) -> bool {
        match self {
            Self::TrackMix { track_id, .. } => *track_id == track.id,
            Self::DeviceParameter { device_id, .. } => {
                track
                    .instrument
                    .as_ref()
                    .is_some_and(|device| device.id == *device_id)
                    || track.effects.iter().any(|device| device.id == *device_id)
            }
            Self::SendLevel { send_id } => sends
                .iter()
                .any(|send| send.id == *send_id && send.track_id == track.id),
            Self::SidechainSendLevel { sidechain_send_id } => sidechain_sends
                .iter()
                .any(|send| send.id == *sidechain_send_id && send.source_track_id == track.id),
            _ => false,
        }
    }
}

impl super::Arrangement {
    /// Resolves a lane's canonical references without requiring an installed plugin.
    pub fn has_automation_target(&self, target: &AutomationTarget) -> bool {
        match target {
            AutomationTarget::TrackMix { track_id, .. } => {
                self.tracks.iter().any(|track| track.id == *track_id)
            }
            AutomationTarget::BusMix { bus_id, .. } => {
                self.mixer.buses.iter().any(|bus| bus.id == *bus_id)
            }
            AutomationTarget::MasterGain => true,
            AutomationTarget::SendLevel { send_id } => {
                self.mixer.sends.iter().any(|send| send.id == *send_id)
            }
            AutomationTarget::SidechainSendLevel { sidechain_send_id } => self
                .mixer
                .sidechain_sends
                .iter()
                .any(|send| send.id == *sidechain_send_id),
            AutomationTarget::DeviceParameter {
                device_id,
                parameter_id,
            } => {
                if parameter_id.trim().is_empty() {
                    return false;
                }
                self.tracks.iter().any(|track| {
                    track.instrument.as_ref().is_some_and(|device| {
                        device.id == *device_id
                            && matches!(device.source, crate::TrackInstrumentSource::Vst3(_))
                    })
                }) || self.effect_device(device_id).is_some_and(|device| {
                    match device.as_internal() {
                        Some(effect) => crate::InternalEffectCatalog::spec(effect.effect_type)
                            .parameter(parameter_id)
                            .is_some_and(|parameter| parameter.automatable),
                        None => true,
                    }
                })
            }
        }
    }

    /// Validates one lane's target and native-parameter automation rules in a single pass.
    ///
    /// # Errors
    ///
    /// Returns a description when the target does not exist, a native parameter
    /// is not automatable, or a discrete native parameter uses linear interpolation.
    pub(crate) fn validate_automation_lane_target(
        &self,
        lane: &AutomationLane,
    ) -> Result<(), String> {
        if let AutomationTarget::DeviceParameter {
            device_id,
            parameter_id,
        } = &lane.target
            && let Some(effect) = self
                .effect_device(device_id)
                .and_then(crate::EffectDevice::as_internal)
        {
            let Some(parameter) =
                crate::InternalEffectCatalog::spec(effect.effect_type).parameter(parameter_id)
            else {
                return Err(format!(
                    "automation lane '{}' references an unknown parameter '{parameter_id}'",
                    lane.id
                ));
            };
            if !parameter.automatable {
                return Err(format!(
                    "automation lane '{}' targets parameter '{parameter_id}' which is not automatable",
                    lane.id
                ));
            }
            if parameter.unit.is_discrete()
                && !matches!(lane.interpolation, AutomationInterpolation::Step)
            {
                return Err(format!(
                    "automation lane '{}' requires step interpolation for the discrete parameter '{parameter_id}'",
                    lane.id
                ));
            }
            return Ok(());
        }
        if !self.has_automation_target(&lane.target) {
            return Err(format!(
                "automation lane '{}' references an unknown target",
                lane.id
            ));
        }
        Ok(())
    }
}

/// A single value on an Automation Lane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AutomationPoint {
    pub id: String,
    #[ts(type = "number")]
    pub tick: TimelineTick,
    pub value: f64,
}

/// Timeline control data for one canonical parameter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AutomationLane {
    pub id: AutomationLaneId,
    pub target: AutomationTarget,
    pub interpolation: AutomationInterpolation,
    pub points: Vec<AutomationPoint>,
}

impl AutomationLane {
    /// Validates and normalizes the points owned by one automation lane.
    pub(crate) fn validate_and_normalize(&mut self) -> Result<(), String> {
        self.id.validate().map_err(|error| error.to_string())?;
        if let AutomationInterpolation::LinearAmplitude { duration_seconds } = self.interpolation
            && (!duration_seconds.is_finite()
                || duration_seconds <= 0.0
                || !matches!(
                    self.target,
                    AutomationTarget::TrackMix {
                        parameter: TrackMixParameter::Volume,
                        ..
                    }
                ))
        {
            return Err(
                "linear amplitude transitions require positive seconds and track volume".into(),
            );
        }
        if self.points.len() > 16_384 {
            return Err(format!(
                "automation lane '{}' contains too many points",
                self.id
            ));
        }
        self.points.sort_by_key(|point| point.tick);
        let mut point_ids = HashSet::new();
        let mut previous_tick = None;
        for point in &self.points {
            if point.id.trim().is_empty() || !point_ids.insert(point.id.as_str()) {
                return Err(format!(
                    "automation lane '{}' has invalid or duplicate point id '{}'",
                    self.id, point.id
                ));
            }
            if previous_tick == Some(point.tick) {
                return Err(format!(
                    "automation lane '{}' has duplicate tick {} at point '{}'",
                    self.id, point.tick.0, point.id
                ));
            }
            let (minimum, maximum) = self.target.value_range();
            if !point.value.is_finite() || !(minimum..=maximum).contains(&point.value) {
                return Err(format!(
                    "automation lane '{}' point '{}' requires a finite value in {minimum}..={maximum}",
                    self.id, point.id
                ));
            }
            previous_tick = Some(point.tick);
        }
        Ok(())
    }

    /// Returns the seconds and lane values the lane passes through.
    ///
    /// Values between two breakpoints follow the lane's interpolation, and the
    /// later of two breakpoints at the same time takes effect. An amplitude
    /// transition the next point interrupts keeps its own target at that point.
    pub fn breakpoints(&self, timebase: &ProjectTimebase) -> Vec<(f64, f64)> {
        let mut breakpoints: Vec<(f64, f64)> = Vec::new();
        for point in &self.points {
            let start = timebase.ticks_to_seconds(point.tick.0);
            let value = point.value.max(SILENCE_DB);
            if let AutomationInterpolation::LinearAmplitude { duration_seconds } =
                self.interpolation
                && let Some(&(_, previous)) = breakpoints.last()
            {
                while breakpoints.last().is_some_and(|(time, _)| *time >= start) {
                    breakpoints.pop();
                }
                breakpoints.push((start, previous));
                breakpoints.push((start + duration_seconds, value));
            } else {
                breakpoints.push((start, value));
            }
        }
        breakpoints
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::arrangement::{Arrangement, Track};
    use crate::domain::timeline::TimelineTick;
    use crate::test_support::{automation_lane_id, device_id, track_id};

    #[test]
    fn native_effect_lanes_require_registered_automatable_parameters() {
        // Arrange
        let mut arrangement = Arrangement::default();
        let mut track = Track::audio(track_id("main"), "Main".into());
        track.effects.push(
            crate::EffectDevice::internal(
                device_id("device:eq"),
                "EQ".into(),
                crate::InternalEffect::new(crate::InternalEffectType::Eq),
            )
            .unwrap(),
        );
        arrangement.tracks.push(track);
        let lane = |parameter_id: &str, interpolation| AutomationLane {
            id: automation_lane_id("automation:eq"),
            target: AutomationTarget::DeviceParameter {
                device_id: device_id("device:eq"),
                parameter_id: parameter_id.into(),
            },
            interpolation,
            points: vec![AutomationPoint {
                id: "point".into(),
                tick: TimelineTick(0),
                value: 0.5,
            }],
        };

        // Act / Assert
        for (parameter_id, interpolation, accepted) in [
            ("hpf_hz", AutomationInterpolation::Linear, true),
            ("band1_enabled", AutomationInterpolation::Step, true),
            ("band1_enabled", AutomationInterpolation::Linear, false),
            ("hpf_enabled", AutomationInterpolation::Step, false),
            ("hpf_slope", AutomationInterpolation::Step, false),
            ("missing", AutomationInterpolation::Linear, false),
        ] {
            let mut candidate = arrangement.clone();
            candidate.automation_lanes = vec![lane(parameter_id, interpolation)];
            assert_eq!(
                Arrangement::validate_and_normalize(&mut candidate).is_ok(),
                accepted,
                "{parameter_id} with {interpolation:?}"
            );
        }
    }

    #[test]
    fn automation_points_are_canonical_and_follow_track_ownership() {
        let mut arrangement = Arrangement::default();
        arrangement
            .tracks
            .push(Track::audio(track_id("main"), "Main".into()));
        arrangement.automation_lanes.push(AutomationLane {
            id: automation_lane_id("automation:main:volume"),
            target: crate::AutomationTarget::TrackMix {
                track_id: track_id("main"),
                parameter: crate::TrackMixParameter::Volume,
            },
            interpolation: crate::AutomationInterpolation::Linear,
            points: vec![
                AutomationPoint {
                    id: "late".into(),
                    tick: TimelineTick(960),
                    value: 24.0,
                },
                AutomationPoint {
                    id: "early".into(),
                    tick: TimelineTick(0),
                    value: -90.0,
                },
            ],
        });

        Arrangement::validate_and_normalize(&mut arrangement).unwrap();

        assert_eq!(arrangement.automation_lanes[0].points[0].id, "early");
        assert_eq!(arrangement.automation_lanes[0].points[0].value, -90.0);
        assert_eq!(arrangement.automation_lanes[0].points[1].value, 24.0);
        for invalid in [f64::NAN, f64::INFINITY, 1000.0] {
            let mut candidate = arrangement.clone();
            candidate.automation_lanes[0].points[0].value = invalid;
            assert!(Arrangement::validate_and_normalize(&mut candidate).is_err());
        }
        let mut duplicate = arrangement.clone();
        duplicate.automation_lanes[0].points[1].tick = TimelineTick(0);
        let error = Arrangement::validate_and_normalize(&mut duplicate).unwrap_err();
        assert!(error.contains("duplicate tick 0") && error.contains("late"));
        duplicate = arrangement.clone();
        duplicate.automation_lanes.push(AutomationLane {
            id: automation_lane_id("another"),
            ..duplicate.automation_lanes[0].clone()
        });
        assert!(Arrangement::validate_and_normalize(&mut duplicate).is_err());
        duplicate = arrangement.clone();
        duplicate.automation_lanes[0].target = AutomationTarget::MasterGain;
        assert!(Arrangement::validate_and_normalize(&mut duplicate).is_err());
        duplicate.automation_lanes[0].points[1].value = 0.0;
        assert!(Arrangement::validate_and_normalize(&mut duplicate).is_ok());
        duplicate.automation_lanes[0].target = AutomationTarget::DeviceParameter {
            device_id: device_id("missing"),
            parameter_id: "gain".into(),
        };
        assert!(Arrangement::validate_and_normalize(&mut duplicate).is_err());
        arrangement.remove_track(&track_id("main")).unwrap();
        assert!(arrangement.automation_lanes.is_empty());
    }
}
