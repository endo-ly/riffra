//! How a Project produces its sound, expanded into seconds and physical values.

use crate::instrument::{InstrumentDefinitions, Parameters, Scale};
use crate::playback::{self, ControlValue, Motion};
use crate::score::production::{EffectSource, EffectSpec, ParameterValue, mix};
use crate::score_yaml::import::score_effects;
use crate::score_yaml::locate::LinkedScore;
use riffra_api::output::{
    AutomationValueUnit, ProductionAutomation, ProductionBus, ProductionControl,
    ProductionControlKind, ProductionDip, ProductionDucking, ProductionEffect,
    ProductionEffectSource, ProductionInterpolation, ProductionMaster, ProductionParameter,
    ProductionParameterRange, ProductionPoint, ProductionSidechain, ProductionSnapshot,
    ProductionTrack, ProductionUnit,
};
use riffra_core::{
    Arrangement, AutomationInterpolation, AutomationLane, AutomationTarget, CreativeSession,
    DeviceId, EffectDevice, EffectDeviceSource, InternalEffect, InternalEffectCatalog,
    InternalParamValue, InternalParameterSpec, ParameterCurve, ProjectTimebase, Track,
    TrackInstrumentSource, WorkState, entire_arrangement_end_tick,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

type ScoreEffects<'a> = BTreeMap<DeviceId, &'a EffectSpec>;

/// Builds the production snapshot of the active Project.
///
/// # Errors
///
/// Returns an error when the linked Score cannot be read or when an Instrument
/// whose parameters the Project controls cannot be inspected.
pub(crate) fn snapshot(
    session: &CreativeSession,
    work: &WorkState,
    definitions: &InstrumentDefinitions<'_>,
) -> Result<ProductionSnapshot, String> {
    let arrangement = &session.arrangement;
    let mixer = &arrangement.mixer;
    let end_tick = entire_arrangement_end_tick(session);
    let linked = LinkedScore::load(session).map_err(|error| error.to_string())?;
    let score_effects = linked
        .as_deref()
        .map(|linked| score_effects(linked.plan()))
        .transpose()
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    Ok(ProductionSnapshot {
        tracks: arrangement
            .tracks
            .iter()
            .map(|track| {
                let work = work.track(&track.id);
                Ok(ProductionTrack {
                    id: track.id.clone(),
                    name: track.name.clone(),
                    kind: track.kind,
                    output_bus_id: track.output_bus_id.clone(),
                    external_audio_source_track_ids: track.external_audio_source_track_ids.clone(),
                    gain_db: track.gain_db,
                    pan: track.pan,
                    muted: work.muted,
                    solo: work.solo,
                    controls: if work.muted {
                        Vec::new()
                    } else {
                        controls(arrangement, track, end_tick, definitions)?
                    },
                    effects: effects(&track.effects, &score_effects),
                })
            })
            .collect::<Result<_, String>>()?,
        buses: mixer
            .buses
            .iter()
            .map(|bus| {
                let work = work.bus(&bus.id);
                ProductionBus {
                    id: bus.id.clone(),
                    name: bus.name.clone(),
                    kind: bus.kind,
                    gain_db: bus.gain_db,
                    pan: bus.pan,
                    muted: work.muted,
                    solo: work.solo,
                    effects: effects(&bus.effects, &score_effects),
                }
            })
            .collect(),
        master: ProductionMaster {
            gain_db: session.settings.master_db,
            effects: effects(&mixer.master_effects, &score_effects),
        },
        sends: mixer.sends.clone(),
        sidechains: mixer
            .sidechain_sends
            .iter()
            .map(|send| {
                Ok(ProductionSidechain {
                    id: send.id.clone(),
                    source_track_id: send.source_track_id.clone(),
                    target_device_id: send.target_device_id.clone(),
                    target_owner: arrangement
                        .device_owner(&send.target_device_id)
                        .ok_or_else(|| {
                            format!("sidechain '{}' feeds an unknown device", send.id)
                        })?,
                    level_db: send.level_db,
                    position: send.position,
                    enabled: send.enabled,
                })
            })
            .collect::<Result<_, String>>()?,
        automation: arrangement
            .automation_lanes
            .iter()
            .filter(|lane| !lane.points.is_empty())
            .map(|lane| automation(arrangement, lane))
            .collect(),
        ducking: linked
            .as_deref()
            .map(|linked| ducking(arrangement, linked, end_tick))
            .transpose()?,
    })
}

fn effects(effects: &[EffectDevice], score_effects: &ScoreEffects<'_>) -> Vec<ProductionEffect> {
    effects
        .iter()
        .map(|effect| ProductionEffect {
            id: effect.id.clone(),
            name: effect.name.clone(),
            bypassed: effect.bypassed,
            source: match &effect.source {
                EffectDeviceSource::Internal(internal) => ProductionEffectSource::Native {
                    kind: internal.effect_type.kind_name(),
                    mode: internal.effect_type.mode_name(),
                    parameters: parameters(internal),
                },
                EffectDeviceSource::Vst3(_) => ProductionEffectSource::Vst3 {
                    score_parameters: score_effects
                        .get(&effect.id)
                        .map(|effect| score_parameters(effect))
                        .unwrap_or_default(),
                },
            },
        })
        .collect()
}

fn parameters(effect: &InternalEffect) -> Vec<ProductionParameter> {
    InternalEffectCatalog::spec(effect.effect_type)
        .parameters
        .iter()
        .map(|spec| ProductionParameter {
            id: &spec.id,
            value: effect.params.get(&spec.id).unwrap_or(&spec.default).clone(),
            unit: spec.unit,
            curve: spec.curve,
            range: (!spec.unit.is_discrete()).then_some(ProductionParameterRange {
                minimum: spec.minimum,
                maximum: spec.maximum,
            }),
        })
        .collect()
}

fn score_parameters(effect: &EffectSpec) -> BTreeMap<String, Value> {
    match &effect.source {
        EffectSource::Vst3(spec) => spec
            .params
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    ParameterValue::Number(value) => json!(value),
                    ParameterValue::Text(display) => json!({ "display": display }),
                    ParameterValue::Bool(value) => json!(value),
                };
                (name.clone(), value)
            })
            .collect(),
        EffectSource::Native(_) => BTreeMap::new(),
    }
}

fn automation(arrangement: &Arrangement, lane: &AutomationLane) -> ProductionAutomation {
    let spec = native_parameter(arrangement, &lane.target);
    let interpolation = match (lane.interpolation, spec.map(|spec| spec.curve)) {
        (AutomationInterpolation::LinearAmplitude { .. }, _) => ProductionInterpolation::Amplitude,
        (AutomationInterpolation::Step, _)
        | (AutomationInterpolation::Linear, Some(ParameterCurve::Discrete)) => {
            ProductionInterpolation::Step
        }
        (AutomationInterpolation::Linear, Some(ParameterCurve::Log2)) => {
            ProductionInterpolation::Log2
        }
        (AutomationInterpolation::Linear, Some(ParameterCurve::Linear) | None) => {
            ProductionInterpolation::Linear
        }
    };
    ProductionAutomation {
        target: lane.target.clone(),
        unit: spec.map_or_else(
            || ProductionUnit::Lane(AutomationValueUnit::of(&lane.target)),
            |spec| ProductionUnit::Parameter(spec.unit),
        ),
        interpolation,
        points: lane
            .breakpoints(&arrangement.timebase)
            .into_iter()
            .map(|(t, value)| ProductionPoint {
                t,
                value: spec.map_or(InternalParamValue::Number(value), |spec| {
                    spec.from_normalized(value)
                }),
            })
            .collect(),
    }
}

/// Returns the catalog entry of a native effect parameter, or `None` for every other target.
fn native_parameter(
    arrangement: &Arrangement,
    target: &AutomationTarget,
) -> Option<&'static InternalParameterSpec> {
    let AutomationTarget::DeviceParameter {
        device_id,
        parameter_id,
    } = target
    else {
        return None;
    };
    let effect = arrangement.effect_device(device_id)?.as_internal()?;
    InternalEffectCatalog::spec(effect.effect_type).parameter(parameter_id)
}

fn ducking(
    arrangement: &Arrangement,
    linked: &LinkedScore,
    end_tick: u64,
) -> Result<Vec<ProductionDucking>, String> {
    let plan = linked.plan();
    let timebase = &arrangement.timebase;
    let project_tick = |tick: u64| tick * u64::from(timebase.ppq) / u64::from(plan.ticks_per_beat);
    let score_track = |id: &str| {
        arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some(id))
    };
    let mut ducking = Vec::new();
    for ducked in mix::ducked_tracks(plan).map_err(|error| error.to_string())? {
        let kit = plan.kit_members.get(ducked.from);
        let source = match kit {
            Some(kit) => score_track(&format!("kit:{kit}")),
            None => score_track(ducked.from),
        };
        let target = if plan.kits.contains_key(ducked.to) {
            score_track(&format!("kit:{}", ducked.to))
        } else {
            score_track(ducked.to)
        };
        // The Project may have dropped a Track its Score still declares.
        let Some((source, target)) = source.zip(target) else {
            continue;
        };
        let source_note = kit.and_then(|_| {
            let trigger = plan.instruments[ducked.from]["trigger_note_midi"].as_u64()?;
            let instrument = source.instrument.as_ref()?;
            instrument.midi.output_note(u8::try_from(trigger).ok()?)
        });
        let next_starts = ducked
            .dips
            .iter()
            .skip(1)
            .map(|dip| dip.start_tick)
            .chain([plan.length_ticks]);
        ducking.push(ProductionDucking {
            source_track_id: source.id.clone(),
            source_note,
            target_track_id: target.id.clone(),
            dips: ducked
                .dips
                .iter()
                .zip(next_starts)
                .map(|(dip, next)| {
                    let start = project_tick(dip.start_tick);
                    let end = project_tick(dip.end_tick.min(next)).min(end_tick);
                    (start, end, dip.depth_db)
                })
                .filter(|(start, end, _)| start < end)
                .map(|(start, end, depth_db)| ProductionDip {
                    start_sec: timebase.ticks_to_seconds(start),
                    end_sec: timebase.ticks_to_seconds(end),
                    depth_db,
                })
                .collect(),
        });
    }
    Ok(ducking)
}

/// Returns the control lanes of one Track, in the order their first control plays.
fn controls(
    arrangement: &Arrangement,
    track: &Track,
    end_tick: u64,
    definitions: &InstrumentDefinitions<'_>,
) -> Result<Vec<ProductionControl>, String> {
    let Some(instrument) = track.instrument.as_ref().filter(|item| !item.bypassed) else {
        return Ok(Vec::new());
    };
    let (internal, parameters) = match &instrument.source {
        TrackInstrumentSource::Internal { resource, .. } => (
            true,
            playback::controls_parameters(arrangement, &track.id)
                .then(|| definitions.parameters(resource))
                .transpose()?,
        ),
        TrackInstrumentSource::Vst3(_) => (false, None),
    };
    let mut lanes: Vec<ControlLane> = Vec::new();
    for control in playback::controls(arrangement, &track.id, parameters.as_deref(), end_tick)? {
        let parameter = |id: &str| ProductionControlKind::Parameter {
            parameter: id.to_owned(),
        };
        let (kind, motion) = match control.value {
            ControlValue::Sustain(_) => continue,
            ControlValue::PitchBend(value) => {
                (ProductionControlKind::PitchBend, Motion::Hold(value))
            }
            ControlValue::ModWheel(value) => (ProductionControlKind::ModWheel, Motion::Hold(value)),
            ControlValue::Aftertouch(value) => {
                (ProductionControlKind::Aftertouch, Motion::Hold(value))
            }
            ControlValue::Parameter { id, value } => (parameter(id), Motion::Hold(value)),
            ControlValue::ParameterRamp { id, ramp } => (parameter(id), Motion::Ramp(ramp)),
            // Internal Instruments ignore every controller without a meaning of its own.
            ControlValue::ControlChange { .. } if internal => continue,
            ControlValue::ControlChange { number, value } => (
                ProductionControlKind::ControlChange { number },
                Motion::Hold(f32::from(value)),
            ),
        };
        let channel = (!internal).then_some(control.channel);
        let motion = (control.tick, motion);
        match lanes
            .iter_mut()
            .find(|lane| lane.kind == kind && lane.channel == channel)
        {
            Some(lane) => lane.motions.push(motion),
            None => lanes.push(ControlLane {
                kind,
                channel,
                motions: vec![motion],
            }),
        }
    }
    lanes
        .into_iter()
        .map(|lane| {
            let initial = initial_value(&lane.kind, parameters.as_deref())?;
            let (interpolation, points) =
                control_points(&lane.motions, initial, &arrangement.timebase);
            Ok(ProductionControl {
                kind: lane.kind,
                channel: lane.channel,
                initial,
                interpolation,
                points,
            })
        })
        .collect()
}

struct ControlLane {
    kind: ProductionControlKind,
    channel: Option<u8>,
    /// Ordered by tick.
    motions: Vec<(u64, Motion)>,
}

fn initial_value(
    kind: &ProductionControlKind,
    parameters: Option<&Parameters>,
) -> Result<Option<f32>, String> {
    match kind {
        ProductionControlKind::PitchBend
        | ProductionControlKind::ModWheel
        | ProductionControlKind::Aftertouch => Ok(Some(0.0)),
        ProductionControlKind::Parameter { parameter } => parameters
            .map(|parameters| parameters.get(parameter).map(|parameter| parameter.default))
            .transpose(),
        ProductionControlKind::ControlChange { .. } => Ok(None),
    }
}

/// Returns the points the motions of one target pass through, and how they connect.
fn control_points(
    motions: &[(u64, Motion)],
    initial: Option<f32>,
    timebase: &ProjectTimebase,
) -> (ProductionInterpolation, Vec<ProductionPoint<f32>>) {
    let scale = motions.iter().find_map(|(_, motion)| match motion {
        Motion::Ramp(ramp) => Some(ramp.scale),
        Motion::Hold(_) => None,
    });
    let interpolation = match scale {
        None => ProductionInterpolation::Step,
        Some(Scale::Linear) => ProductionInterpolation::Linear,
        Some(Scale::Log2) => ProductionInterpolation::Log2,
    };
    let mut points = Vec::with_capacity(motions.len());
    let mut push = |tick, value| {
        points.push(ProductionPoint {
            t: timebase.ticks_to_seconds(tick),
            value,
        });
    };
    let mut held = initial;
    for (index, (tick, motion)) in motions.iter().enumerate() {
        let next = motions.get(index + 1).map(|(tick, _)| *tick);
        // Only a line that also slopes needs the value a hold ends on.
        if scale.is_some()
            && let Some(held) = held
        {
            push(*tick, held);
        }
        match motion {
            Motion::Hold(value) => push(*tick, *value),
            Motion::Ramp(ramp) => {
                if held.is_none_or(|held| held != ramp.from) {
                    push(*tick, ramp.from);
                }
                if next.is_none_or(|next| ramp.end_tick < next) {
                    push(ramp.end_tick, ramp.to);
                }
            }
        }
        held = next.map(|next| motion.value_at(*tick, next, timebase));
    }
    (interpolation, points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score_yaml::import::tests::session_from_score;
    use crate::test_support::{built_in_catalog, plugin_catalog, self_describing_definitions};
    use riffra_core::{
        InstrumentControlEventKind, MidiEvent, MidiEventKind, TimelineTick, TrackInstrument,
    };
    use std::path::PathBuf;

    const SCORE: &str = r#"{
        "meta":{"title":"Production","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
        "form":[
            {"section":"a","bars":1,"tonic":"C","scale":"ionian"},
            {"section":"b","bars":1,"tonic":"C","scale":"ionian","bpm":60,"meter":"3/4"},
            {"section":"a","bars":1,"tonic":"C","scale":"ionian","bpm":120,"meter":"4/4"}
        ],
        "phrases":{"g":["5:4"]},
        "drums":{"beat":{"kick":"x...x.......x..."}},
        "sections":{
            "a":{"drums":"beat","events":[
                {"kind":"sustain","instrument":"lead","at":{"bar":1,"step":1},"down":true},
                {"kind":"mod_wheel","instrument":"lead","at":{"bar":1,"step":2},"value":0.5},
                {"kind":"automation","instrument":"lead","at":{"bar":1,"step":9},"duration_quarters":2,"parameter":"macro.tone","from_value":0.75,"to_value":1}
            ]},
            "b":{"events":[
                {"kind":"phrase","instrument":"lead","phrase":"g","at":{"bar":1,"step":1}},
                {"kind":"automation","instrument":"lead","at":{"bar":1,"step":1},"duration_quarters":2,"parameter":"filter.cutoff","from_value":100,"to_value":1600},
                {"kind":"parameter_change","instrument":"lead","at":{"bar":1,"step":9},"parameter":"filter.cutoff","native_value":400}
            ]}
        },
        "instruments":{
            "lead":{"preset":"TEST-001","effects":[{"id":"comp","native":{"type":"compressor","params":{"ratio":3.5}}}]},
            "kick":{"kit":"drums","trigger_note_midi":36}
        },
        "kits":{"drums":{"source":{"vst3":{"plugin":"Drums"}},"effects":[{"id":"air","vst3":{"plugin":"EQ"}}]}},
        "mix":{
            "sidechain":[{"from":"drums","to":{"instrument":"lead","effect":"comp"}}],
            "automation":[
                {"target":{"effect":{"instrument":"lead","id":"comp"},"parameter":"sc_freq_hz"},"section":"b","points":[{"at":{"bar":1,"step":1},"value":100},{"at":{"bar":1,"step":9},"value":400}]},
                {"target":{"instrument":"lead","parameter":"pan"},"section":"b","interpolation":"step","points":[{"at":{"bar":1,"step":1},"value":-1},{"at":{"bar":1,"step":9},"value":1}]}
            ],
            "ducking":[
                {"from":"kick","to":"lead","depth_db":-6,"release_quarters":"3/2"},
                {"from":"kick","to":"lead","section":"a","depth_db":-5,"release_quarters":"3/2"},
                {"from":"kick","to":"lead","section":"a","occurrence":2,"depth_db":-3,"release_quarters":2},
                {"from":"lead","to":"drums","depth_db":-4,"release_quarters":1}
            ]
        }
    }"#;

    const DEFINITION: &str = r#"{
        "parameters":[
            {"id":"macro.tone","default":0,"min":0,"max":1,"scale":"linear"},
            {"id":"filter.cutoff","default":100,"min":20,"max":20000,"scale":"log2"}
        ],
        "layers":[{"id":"main","trigger":{"event":"note_on","key_min":0,"key_max":127,"velocity_min":1,"velocity_max":127}}]
    }"#;

    struct Fixture {
        root: PathBuf,
        session: CreativeSession,
    }

    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("riffra-production-{}", uuid::Uuid::now_v7()));
            let catalog = built_in_catalog(&root, DEFINITION);
            plugin_catalog(&root);
            let session = session_from_score(SCORE, &root.join("song"), &root, &catalog);
            Self { root, session }
        }

        fn snapshot(&self, work: &WorkState) -> Value {
            let catalog = built_in_catalog(&self.root, DEFINITION);
            let definitions = self_describing_definitions(&catalog, &self.root);
            serde_json::to_value(snapshot(&self.session, work, &definitions).unwrap()).unwrap()
        }

        fn whole_song(&self) -> Value {
            self.snapshot(&WorkState::for_song(&self.session))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn find<'a>(items: &'a Value, key: &str, value: &str) -> &'a Value {
        items
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item.pointer(key).is_some_and(|found| found == value))
            .unwrap_or_else(|| panic!("no {key} {value} in {items:#}"))
    }

    /// Reads a line the way a consumer of `visual.json` does.
    fn value_at(line: &Value, t: f64) -> f64 {
        let points = line["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|point| {
                (
                    point["t"].as_f64().unwrap(),
                    point["value"].as_f64().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert!(points.is_sorted_by_key(|(t, _)| *t));
        let next = points.partition_point(|(at, _)| *at <= t);
        if next == 0 {
            return line["initial"].as_f64().unwrap_or(points[0].1);
        }
        let (t0, v0) = points[next - 1];
        let Some((t1, v1)) = points.get(next).copied() else {
            return v0;
        };
        let x = (t - t0) / (t1 - t0);
        let gain = |db: f64| 10.0_f64.powf(db / 20.0);
        match line["interpolation"].as_str().unwrap() {
            "step" => v0,
            "linear" => v0 + (v1 - v0) * x,
            "log2" => v0 * (v1 / v0).powf(x),
            "amplitude" => 20.0 * (gain(v0) + (gain(v1) - gain(v0)) * x).log10(),
            other => panic!("unknown interpolation {other}"),
        }
    }

    fn assert_line(line: &Value, expected: &[(f64, f64)]) {
        for (t, value) in expected {
            let actual = value_at(line, *t);
            assert!(
                (actual - value).abs() < 0.001,
                "{actual} != {value} at {t} in {line:#}"
            );
        }
    }

    #[test]
    fn controls_replay_tempo_changes_and_interrupted_ramps() {
        // Arrange
        let mut fixture = Fixture::new();
        // A Score cannot overlap its ramps, but an edited Project can.
        for clip in &mut fixture.session.arrangement.midi_clips {
            for event in &mut clip.instrument_control_events {
                if let InstrumentControlEventKind::ParameterRamp { duration_ticks, .. } =
                    &mut event.kind
                {
                    *duration_ticks = *duration_ticks / 2 * 3;
                }
            }
        }

        // Act
        let production = fixture.whole_song();

        // Assert
        let controls = &find(&production["tracks"], "/name", "lead")["controls"];
        assert_eq!(controls.as_array().unwrap().len(), 3);
        let wheel = find(controls, "/kind", "modWheel");
        assert_eq!(wheel["interpolation"], "step");
        assert!(wheel.get("channel").is_none());
        assert_line(wheel, &[(0.0, 0.0), (0.124, 0.0), (0.125, 0.5)]);
        let tone = find(controls, "/parameter", "macro.tone");
        assert_eq!(tone["interpolation"], "linear");
        assert_line(
            tone,
            &[
                (0.9, 0.0),
                (1.0, 0.75),
                (2.0, 0.875),
                (3.0, 1.0),
                (4.0, 1.0),
                (5.5, 1.0),
                (6.0, 0.75),
                (6.5, 0.833_333_3),
            ],
        );
        let cutoff = find(controls, "/parameter", "filter.cutoff");
        assert_eq!(cutoff["interpolation"], "log2");
        assert_line(
            cutoff,
            &[
                (0.0, 100.0),
                (2.0, 100.0),
                (3.5, 400.0),
                (3.999_999_9, 634.960),
                (4.0, 400.0),
                (6.0, 400.0),
            ],
        );
    }

    #[test]
    fn silent_tracks_have_no_controls_and_plugins_keep_channels_and_controllers_apart() {
        // Arrange
        let mut fixture = Fixture::new();
        let controller = |id: &str, channel, data1, data2| MidiEvent {
            id: id.into(),
            kind: MidiEventKind::ControlChange,
            tick: TimelineTick(0),
            channel,
            data1,
            data2,
        };
        let arrangement = &mut fixture.session.arrangement;
        let lead = arrangement
            .tracks
            .iter()
            .position(|track| track.name == "lead")
            .unwrap();
        let id = arrangement.tracks[lead].id.clone();
        arrangement
            .midi_clips
            .iter_mut()
            .find(|clip| clip.track_id == id)
            .unwrap()
            .events = vec![
            controller("first", 1, 11, 90),
            controller("second", 2, 11, 30),
        ];
        let mut muted = WorkState::for_song(&fixture.session);
        muted.track_mut(&id).muted = true;

        // Act
        let internal = fixture.whole_song();
        let silent = fixture.snapshot(&muted);
        fixture.session.arrangement.tracks[lead].instrument = Some(
            TrackInstrument::vst3(
                "device:plugin".try_into().unwrap(),
                "Plugin".into(),
                "plugin.vst3".into(),
            )
            .unwrap(),
        );
        let plugin = fixture.whole_song();

        // Assert
        assert_eq!(
            internal["tracks"][lead]["controls"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(silent["tracks"][lead]["controls"], json!([]));
        assert_eq!(silent["tracks"][lead]["muted"], true);
        let controllers = plugin["tracks"][lead]["controls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|control| control["kind"] == "controlChange")
            .collect::<Vec<_>>();
        assert_eq!(
            controllers,
            [
                &json!({"kind":"controlChange","number":11,"channel":1,"interpolation":"step","points":[{"t":0.0,"value":90.0}]}),
                &json!({"kind":"controlChange","number":11,"channel":2,"interpolation":"step","points":[{"t":0.0,"value":30.0}]}),
            ]
        );
    }

    #[test]
    fn effects_routing_and_automation_use_physical_values_and_known_ids() {
        // Arrange
        let mut fixture = Fixture::new();
        let source = fixture.session.score_source.as_mut().unwrap();
        source.yaml = source
            .yaml
            .replace(
                r#""plugin":"EQ""#,
                r#""plugin":"EQ","params":{"Gain":0.25,"Mode":{"display":"Wide"}}"#,
            )
            .into();
        let volume = fixture
            .session
            .arrangement
            .automation_lanes
            .iter_mut()
            .find(|lane| {
                matches!(&lane.target, AutomationTarget::TrackMix { track_id, parameter }
                if track_id.as_str().ends_with("lead")
                    && *parameter == riffra_core::TrackMixParameter::Volume)
            })
            .unwrap();
        volume.interpolation = AutomationInterpolation::LinearAmplitude {
            duration_seconds: 0.5,
        };
        volume.points.truncate(2);
        volume.points[0].tick = TimelineTick(0);
        volume.points[0].value = 0.0;
        volume.points[1].tick = TimelineTick(480);
        volume.points[1].value = -6.020_6;

        // Act
        let production = fixture.whole_song();

        // Assert
        let lead = find(&production["tracks"], "/name", "lead");
        let compressor = &lead["effects"][0];
        let parameters = &compressor["source"]["parameters"];
        assert_eq!(compressor["source"]["kind"], "compressor");
        assert_eq!(compressor["source"]["mode"], "clean");
        assert_eq!(find(parameters, "/id", "ratio")["value"], 3.5);
        let spec = InternalEffectCatalog::spec(
            riffra_core::InternalEffectType::from_kind_and_mode("compressor", Some("clean"))
                .unwrap(),
        );
        assert_eq!(parameters.as_array().unwrap().len(), spec.parameters.len());
        assert_eq!(
            find(parameters, "/id", "attack_ms")["value"],
            serde_json::to_value(&spec.parameter("attack_ms").unwrap().default).unwrap()
        );
        assert!(find(parameters, "/id", "detector").get("minimum").is_none());

        assert_eq!(
            find(&production["tracks"], "/name", "drums")["effects"][0]["source"],
            json!({"type":"vst3","scoreParameters":{"Gain":0.25,"Mode":{"display":"Wide"}}})
        );

        let sidechain = &production["sidechains"][0];
        assert_eq!(sidechain["targetDeviceId"], compressor["id"]);
        assert_eq!(
            sidechain["targetOwner"],
            json!({"kind":"track","id":lead["id"]})
        );
        find(
            &production["tracks"],
            "/id",
            sidechain["sourceTrackId"].as_str().unwrap(),
        );

        let automation = &production["automation"];
        let frequency = find(automation, "/target/parameterId", "sc_freq_hz");
        assert_eq!(frequency["target"]["deviceId"], compressor["id"]);
        assert_eq!(frequency["unit"], "hz");
        assert_eq!(frequency["interpolation"], "log2");
        assert_line(frequency, &[(0.0, 100.0), (3.0, 200.0), (6.0, 400.0)]);
        let pan = find(automation, "/target/parameter", "pan");
        assert_eq!(pan["unit"], "pan");
        assert_line(pan, &[(3.9, -1.0), (4.0, 1.0)]);
        let volume = find(automation, "/interpolation", "amplitude");
        assert_eq!(volume["unit"], "db");
        assert_line(volume, &[(0.5, 0.0), (0.75, -2.498_8), (1.0, -6.020_6)]);
    }

    #[test]
    fn ducking_follows_the_declaration_in_effect_and_ends_at_the_next_dip() {
        // Arrange
        let mut fixture = Fixture::new();

        // Act
        let linked = fixture.whole_song();
        fixture.session.score_source = None;
        let unlinked = fixture.whole_song();

        // Assert
        let lead = &find(&linked["tracks"], "/name", "lead")["id"];
        let drums = &find(&linked["tracks"], "/name", "drums")["id"];
        let dips = |target: &Value| {
            find(
                &linked["ducking"],
                "/targetTrackId",
                target.as_str().unwrap(),
            )["dips"]
                .as_array()
                .unwrap()
                .iter()
                .map(|dip| {
                    ["startSec", "endSec", "depthDb"].map(|field| dip[field].as_f64().unwrap())
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            dips(lead),
            [
                [0.0, 0.5, -5.0],
                [0.5, 1.25, -5.0],
                [1.5, 2.5, -5.0],
                [5.0, 5.5, -3.0],
                [5.5, 6.5, -3.0],
                [6.5, 7.0, -3.0],
            ]
        );
        assert_eq!(dips(drums), [[2.0, 3.0, -4.0]]);
        let sources = linked["ducking"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| (&item["sourceTrackId"], &item["sourceNote"]))
            .collect::<Vec<_>>();
        assert_eq!(sources, [(lead, &Value::Null), (drums, &json!(36))]);
        assert!(unlinked.get("ducking").is_none());
    }
}
