//! Live Timeline projection assembly for one Host.

use super::HostState;
use super::observations::PluginObservations;
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{CreativeSession, WorkState};
use riffra_engine::AudioSupervisor;
use riffra_engine::execution::{ProjectedTimeline, project_session};
use riffra_host::LibraryDb;

/// Builds a projection for a proposed Session without observation tokens.
pub(crate) fn project_proposed_session(
    library_db: &LibraryDb,
    built_in_instruments: &BuiltInInstrumentCatalog,
    audio: &AudioSupervisor,
    project_id: &str,
    session: &CreativeSession,
    work: &WorkState,
) -> Result<ProjectedTimeline, String> {
    project_session(
        library_db,
        built_in_instruments,
        project_id,
        session,
        work,
        &audio.query().quarantined_plugin_paths(),
    )
}

/// Builds the projection for the live canonical Session, including
/// acknowledged observation tokens.
pub(crate) fn project_live_session(
    library_db: &LibraryDb,
    built_in_instruments: &BuiltInInstrumentCatalog,
    audio: &AudioSupervisor,
    observations: &PluginObservations,
    project_id: &str,
    session: &CreativeSession,
    work: &WorkState,
) -> Result<ProjectedTimeline, String> {
    let mut projection = project_proposed_session(
        library_db,
        built_in_instruments,
        audio,
        project_id,
        session,
        work,
    )?;
    observations
        .inject_timeline_tokens(&mut projection, audio.query().runtime_generation())
        .map_err(|error| error.to_string())?;
    Ok(projection)
}

impl HostState {
    pub(crate) fn runtime_generation(&self) -> u64 {
        self.audio.query().runtime_generation()
    }

    pub(crate) fn project_proposed_session(
        &self,
        project_id: &str,
        session: &CreativeSession,
        work: &WorkState,
    ) -> Result<ProjectedTimeline, String> {
        project_proposed_session(
            &self.library_db,
            self.built_in_instruments.as_ref(),
            &self.audio,
            project_id,
            session,
            work,
        )
    }

    pub(crate) fn project_live_session(
        &self,
        project_id: &str,
        session: &CreativeSession,
        work: &WorkState,
    ) -> Result<ProjectedTimeline, String> {
        project_live_session(
            &self.library_db,
            self.built_in_instruments.as_ref(),
            &self.audio,
            self.plugin_observations.as_ref(),
            project_id,
            session,
            work,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::PublishOptions;
    use riffra_api::ControlOutput;
    use riffra_api::output::{PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport};
    use riffra_control::{ControlRequest, RequestOrigin};
    use riffra_core::{CreativeSession, DeviceId, EffectDevice, EffectOwner, Track};
    use riffra_engine::execution::{GraphEffectDevice, GraphPluginState};
    use riffra_engine::{AudioSupervisor, CapturedPluginState, RuntimePluginState};
    use std::sync::Arc;

    fn plugin_host(
        label: &str,
        program_index: Option<u32>,
    ) -> (
        std::path::PathBuf,
        Arc<HostState>,
        String,
        EffectOwner,
        DeviceId,
    ) {
        let root = std::env::temp_dir().join(format!(
            "riffra-projection-{label}-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let plugin_path = root.join("Effect.vst3");
        std::fs::write(&plugin_path, b"plugin").unwrap();
        let plugin_path = plugin_path.to_string_lossy().into_owned();
        riffra_catalog::plugins::save(
            &root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![PluginEntry {
                    id: "effect".into(),
                    name: "Effect".into(),
                    vendor: None,
                    version: None,
                    identifier: Some("effect-class".into()),
                    format: PluginFormat::Vst3,
                    role: Some(PluginRole::Effect),
                    path: plugin_path.clone(),
                    bundle: false,
                    modified_at_ms: None,
                    scan_state: PluginScanState::Validated,
                    realtime_warm_up_seconds: None,
                    plays_own_score: false,
                }],
                issues: Vec::new(),
            },
        )
        .unwrap();
        let mut session = CreativeSession::new(1);
        let mut track = Track::audio("track:1".try_into().unwrap(), "Track".into());
        let mut device =
            EffectDevice::new("device:1".try_into().unwrap(), "Effect".into(), plugin_path)
                .unwrap();
        let plugin = device.as_vst3_mut().unwrap();
        plugin.parameter_values = vec![0.25];
        plugin.state_data = Some("b2xk".into());
        plugin.program_index = program_index;
        track.effects.push(device);
        session.arrangement.tracks.push(track);
        let state = HostState::for_test(&root, session, AudioSupervisor::offline("test"), true);
        let project_id = state.project.read().canonical.project_id.clone();
        let owner = EffectOwner::Track {
            id: "track:1".try_into().unwrap(),
        };
        let device_id = "device:1".try_into().unwrap();
        (root, state, project_id, owner, device_id)
    }

    fn projected_plugin(state: &HostState, project_id: &str) -> GraphPluginState {
        let canonical = state.project.read().canonical.clone();
        let projection = state
            .project_live_session(project_id, &canonical.session, &canonical.work)
            .unwrap();
        let GraphEffectDevice::Vst3 { state: plugin, .. } =
            &projection.snapshot.graph.tracks[0].effects[0]
        else {
            panic!("expected a VST3 effect");
        };
        plugin.clone()
    }

    fn dispatch(
        state: &Arc<HostState>,
        project_id: &str,
        command: &str,
        params: serde_json::Value,
    ) -> ControlOutput {
        let response = state.dispatch_request(
            ControlRequest::new(command, RequestOrigin::Agent, command, params)
                .with_expected_project_id(project_id.to_owned()),
        );
        assert!(response.ok, "{command} failed: {:?}", response.error);
        ControlOutput::try_from(response.result.unwrap()).unwrap()
    }

    #[test]
    fn canonical_device_edits_clear_the_acknowledged_token_without_changing_the_plugin_binary() {
        // Arrange
        let (root, state, project_id, owner, device_id) = plugin_host("device-edits", Some(2));
        let generation = state.runtime_generation();
        let initial = projected_plugin(&state, &project_id);
        state
            .plugin_observations
            .record_timeline_token(owner.clone(), device_id.clone(), 4, generation)
            .unwrap();
        assert_eq!(
            projected_plugin(&state, &project_id).acknowledged_edit_token,
            Some(4)
        );

        // Act: the canonical commit behind device.parameter.set.
        let mut writer = state.project.write(crate::test_support::commit_source());
        let committed = writer
            .commit(|mut app| app.set_device_parameter(&owner, &device_id, 0, 0.75))
            .unwrap();
        drop(writer);
        state.finalize_commit(committed, PublishOptions::RUNTIME);

        // Assert
        let parameter_changed = projected_plugin(&state, &project_id);
        assert_eq!(parameter_changed.acknowledged_edit_token, None);
        assert_eq!(parameter_changed.parameter_values, [0.75]);
        assert_eq!(parameter_changed.state_file_path, initial.state_file_path);
        assert_eq!(parameter_changed.program_index, Some(2));

        // Act: bypass through the API.
        state
            .plugin_observations
            .record_timeline_token(owner.clone(), device_id.clone(), 5, generation)
            .unwrap();
        assert_eq!(
            projected_plugin(&state, &project_id).acknowledged_edit_token,
            Some(5)
        );
        dispatch(
            &state,
            &project_id,
            "device.bypass",
            serde_json::json!({
                "owner": {"kind": "track", "id": "track:1"},
                "deviceId": "device:1",
                "bypassed": true,
            }),
        );

        // Assert
        let bypassed = projected_plugin(&state, &project_id);
        assert_eq!(bypassed.acknowledged_edit_token, None);
        assert!(bypassed.bypassed);

        // Act: plugin.state.set through the API.
        state
            .plugin_observations
            .record_timeline_token(owner, device_id, 6, generation)
            .unwrap();
        assert_eq!(
            projected_plugin(&state, &project_id).acknowledged_edit_token,
            Some(6)
        );
        let plugin_path = state.project.read().canonical.session.arrangement.tracks[0].effects[0]
            .as_vst3()
            .unwrap()
            .path
            .clone();
        dispatch(
            &state,
            &project_id,
            "plugin.state.set",
            serde_json::json!({
                "owner": {"kind": "track", "id": "track:1"},
                "deviceId": "device:1",
                "state": {
                    "schemaVersion": 2,
                    "pluginIdentifier": "effect-class",
                    "pluginPath": plugin_path,
                    "parameterValues": [0.5],
                    "stateData": "bmV3",
                },
            }),
        );

        // Assert
        let replaced = projected_plugin(&state, &project_id);
        assert_eq!(replaced.acknowledged_edit_token, None);
        assert_eq!(replaced.parameter_values, [0.5]);
        assert_ne!(replaced.state_file_path, initial.state_file_path);
        assert_eq!(replaced.program_index, None);
        assert!(replaced.bypassed);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn history_moves_clear_the_acknowledged_token() {
        // Arrange
        let (root, state, project_id, owner, device_id) = plugin_host("history", Some(2));
        let generation = state.runtime_generation();
        let mut writer = state.project.write(crate::test_support::commit_source());
        let committed = writer
            .commit(|mut app| app.set_device_parameter(&owner, &device_id, 0, 0.75))
            .unwrap();
        drop(writer);
        state.finalize_commit(committed, PublishOptions::RUNTIME);
        state
            .plugin_observations
            .record_timeline_token(owner.clone(), device_id.clone(), 7, generation)
            .unwrap();
        assert_eq!(
            projected_plugin(&state, &project_id).acknowledged_edit_token,
            Some(7)
        );

        // Act: Undo
        dispatch(&state, &project_id, "history.undo", serde_json::json!({}));

        // Assert
        let undone = projected_plugin(&state, &project_id);
        assert_eq!(undone.acknowledged_edit_token, None);
        assert_eq!(undone.parameter_values, [0.25]);

        // Act: Redo
        state
            .plugin_observations
            .record_timeline_token(owner, device_id, 8, generation)
            .unwrap();
        assert_eq!(
            projected_plugin(&state, &project_id).acknowledged_edit_token,
            Some(8)
        );
        dispatch(&state, &project_id, "history.redo", serde_json::json!({}));

        // Assert
        let redone = projected_plugin(&state, &project_id);
        assert_eq!(redone.acknowledged_edit_token, None);
        assert_eq!(redone.parameter_values, [0.75]);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn program_convergence_acknowledges_the_captured_edit_token() {
        // Arrange
        let (root, state, project_id, owner, device_id) = plugin_host("program-convergence", None);
        let source = crate::test_support::commit_source();
        let mut writer = state.project.write(source.clone());
        let committed = writer
            .commit(|mut app| app.set_plugin_program(&owner, &device_id, 2))
            .unwrap();
        drop(writer);
        let (program_mutation, _) = state.finalize_commit(committed, PublishOptions::RUNTIME);
        let selected = projected_plugin(&state, &project_id);
        assert_eq!(selected.program_index, Some(2));
        assert_eq!(selected.acknowledged_edit_token, None);

        // Act
        let writer = state.project.write(source.clone());
        state
            .converge_plugin_program(
                writer,
                &project_id,
                &owner,
                &device_id,
                program_mutation,
                CapturedPluginState {
                    state: RuntimePluginState {
                        parameter_values: vec![0.75],
                        state_data: Some("bmV3".into()),
                        program_index: Some(2),
                    },
                    edit_token: 9,
                },
            )
            .unwrap();

        // Assert
        let converged = projected_plugin(&state, &project_id);
        assert_eq!(converged.program_index, Some(2));
        assert_eq!(converged.parameter_values, [0.75]);
        assert_eq!(converged.acknowledged_edit_token, Some(9));
        assert_ne!(converged.state_file_path, selected.state_file_path);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }
}
