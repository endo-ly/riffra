//! Track, marker, range, and automation command helpers.

use super::{DispatchError, HostDispatcher};
use crate::api::params::TimebaseUpdateParams;
use riffra_core::ProjectTimebase;

impl HostDispatcher<'_> {
    pub(super) fn timebase_update(
        &self,
        mut current: ProjectTimebase,
        params: TimebaseUpdateParams,
    ) -> Result<ProjectTimebase, DispatchError> {
        if params.bpm.is_none()
            && params.time_signature_numerator.is_none()
            && params.time_signature_denominator.is_none()
        {
            return Err(DispatchError::invalid_request(
                "timebase update requires at least one field",
            ));
        }
        if let Some(bpm) = params.bpm {
            current.tempo_changes[0].bpm = bpm;
        }
        if let Some(numerator) = params.time_signature_numerator {
            current.time_signature_changes[0].numerator = numerator;
        }
        if let Some(denominator) = params.time_signature_denominator {
            current.time_signature_changes[0].denominator = denominator;
        }
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use crate::dispatcher::Dispatcher;
    use crate::test_support::{command, mutated_session, mutated_work, output_value};
    use riffra_host::now_ms;
    use serde_json::json;
    use std::fs;

    #[test]
    fn track_list_omits_device_parameter_values() {
        let root = std::env::temp_dir().join(format!("riffra-dispatcher-track-list-{}", now_ms()));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let added = dispatcher
            .dispatch(command(
                "track.add",
                json!({"name":"Keys","kind":"instrument"}),
            ))
            .unwrap();
        let track_id = mutated_session(&added).arrangement.tracks[0].id.clone();
        let instrument = dispatcher
            .dispatch(command(
                "instrument.vst3.set",
                json!({
                    "trackId": track_id,
                    "pluginPath": "C:\\Plugins\\Synth.vst3"
                }),
            ))
            .unwrap();
        let device_id = mutated_session(&instrument).arrangement.tracks[0]
            .instrument
            .as_ref()
            .unwrap()
            .id
            .clone();
        dispatcher
            .dispatch(command(
                "session.apply",
                json!({"operations":[{"command":"device.parameter.set","params":{
                    "owner": {"kind":"track","id":track_id},
                    "deviceId": device_id,
                    "parameterIndex": 0,
                    "value": 0.5
                }}]}),
            ))
            .unwrap();
        dispatcher
            .dispatch(
                command(
                    "effect.add",
                    json!({"owner":{"kind":"track","id":track_id}, "pluginPath": "C:/Plugins/Delay.vst3"}),
                ))
            .unwrap();

        let session = dispatcher
            .dispatch(command("session.get", json!({})))
            .unwrap();
        assert_eq!(
            output_value(&session)["session"]["arrangement"]["tracks"][0]["instrument"]["source"]["parameterValues"]
                [0],
            0.5
        );
        let listed = output_value(
            &dispatcher
                .dispatch(command("track.list", json!({})))
                .unwrap(),
        );
        let track = &listed[0];
        assert_eq!(track["name"], "Keys");
        assert!(track["instrument"].get("parameterValues").is_none());
        let effects = track["effects"].as_array().unwrap();
        assert_eq!(effects.len(), 1);
        assert!(effects[0].get("parameterValues").is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn timebase_update_patches_only_the_requested_fields() {
        let root = std::env::temp_dir().join(format!("riffra-dispatcher-timebase-{}", now_ms()));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();

        // Arrange: only the tempo is patched first.
        let tempo_only = dispatcher
            .dispatch(command("music.timebase.update", json!({"bpm": 140.0})))
            .unwrap();

        assert_eq!(mutated_session(&tempo_only).arrangement.timebase.ppq, 960);
        assert_eq!(
            mutated_session(&tempo_only)
                .arrangement
                .timebase
                .tempo_changes[0]
                .bpm,
            140.0
        );
        assert_eq!(
            mutated_session(&tempo_only)
                .arrangement
                .timebase
                .time_signature_changes[0]
                .numerator,
            4
        );

        // Act: the meter is patched while the tempo changes again.
        let patched = dispatcher
            .dispatch(command(
                "music.timebase.update",
                json!({
                    "bpm": 100.0,
                    "timeSignatureNumerator": 7,
                    "timeSignatureDenominator": 8
                }),
            ))
            .unwrap();

        // Assert
        assert_eq!(
            mutated_session(&patched).arrangement.timebase,
            riffra_core::ProjectTimebase {
                ppq: 960,
                tempo_changes: vec![riffra_core::TempoChange {
                    tick: 0,
                    bpm: 100.0
                }],
                time_signature_changes: vec![riffra_core::TimeSignatureChange {
                    tick: 0,
                    numerator: 7,
                    denominator: 8
                }],
            }
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn marker_and_ranges_convert_positions_using_the_current_meter() {
        let root =
            std::env::temp_dir().join(format!("riffra-dispatcher-musical-position-{}", now_ms()));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();

        dispatcher
            .dispatch(command(
                "music.timebase.update",
                json!({"timeSignatureNumerator":3,"timeSignatureDenominator":4}),
            ))
            .unwrap();
        let marker = dispatcher
            .dispatch(command(
                "music.marker.add",
                json!({"name":"Chorus","position":"5:1"}),
            ))
            .unwrap();
        assert_eq!(mutated_work(&marker).markers[0].tick, 4 * 3 * 960);

        let looped = dispatcher
            .dispatch(command(
                "transport.loop.set",
                json!({"enabled":true,"start":"5:1","end":"9:1"}),
            ))
            .unwrap();
        let work = mutated_work(&looped);
        assert_eq!(work.loop_range.start_tick.0, 4 * 3 * 960);
        assert_eq!(work.loop_range.end_tick.0, 8 * 3 * 960);

        let punched = dispatcher
            .dispatch(command(
                "record.punch.set",
                json!({"enabled":true,"start":"9:1","end":"13:1"}),
            ))
            .unwrap();
        let punch = mutated_work(&punched).punch_range.unwrap();
        assert_eq!(punch.start_tick.0, 8 * 3 * 960);
        assert_eq!(punch.end_tick.0, 12 * 3 * 960);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn read_commands_return_the_work_state_beside_the_song() {
        // Arrange
        let root = std::env::temp_dir().join(format!("riffra-dispatcher-work-reads-{}", now_ms()));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let bus = dispatcher
            .dispatch(command(
                "mixer.bus.add",
                json!({"name":"Group","kind":"group"}),
            ))
            .unwrap();
        let bus_id = output_value(&bus)["createdEntityIds"]["buses"][0]
            .as_str()
            .unwrap()
            .to_owned();

        // Act
        dispatcher
            .dispatch(command(
                "mixer.bus.update",
                json!({"busId": bus_id, "patch": {"muted": true}}),
            ))
            .unwrap();
        dispatcher
            .dispatch(command(
                "render.settings.set",
                json!({"tailSeconds": 2.5, "sampleRate": 48000}),
            ))
            .unwrap();
        let read =
            |name: &str| output_value(&dispatcher.dispatch(command(name, json!({}))).unwrap());

        // Assert
        assert_eq!(read("mixer.bus.list")[0]["muted"], true);
        assert_eq!(read("mixer.get")["buses"][0]["muted"], true);
        let mixdown = read("render.settings.get");
        assert_eq!(mixdown["tailSeconds"], 2.5);
        assert_eq!(mixdown["sampleRate"], 48000);
        let session = read("session.get");
        assert_eq!(session["work"]["buses"][bus_id]["muted"], true);
        assert!(session["session"]["arrangement"]["mixer"]["buses"][0]["muted"].is_null());
        let _ = fs::remove_dir_all(root);
    }
}
