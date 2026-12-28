//! Standalone Project container commands.
use super::{DispatchError, DispatchResult, HostDispatcher};
use riffra_api::output::{ProjectActivationResult, ScoreDiagnostic, ScoreRebuild, ScoreRestore};
use riffra_api::{ControlOutput, ProjectCommand};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::application::SessionSettingsPatch;
use riffra_core::now_ms;
use riffra_core::{CommitSource, Origin};
use riffra_host::open_project::{Committed, OpenProject, ProjectWriter};
use riffra_score::instrument::InstrumentDefinitions;
use riffra_score::score_yaml::inputs::ScoreInputs;
use std::path::Path;

impl HostDispatcher<'_> {
    fn instrument_definitions(&self) -> InstrumentDefinitions<'_> {
        InstrumentDefinitions::new(&self.built_in_instruments, &self.data_root, &self.sonalloy)
    }

    pub(super) fn execute_project_read(
        &self,
        command: ProjectCommand,
        canonical: &riffra_core::CanonicalState,
    ) -> Result<DispatchResult, DispatchError> {
        match command {
            ProjectCommand::ProjectList(_) => Ok(DispatchResult {
                output: ControlOutput::ProjectState(self.project_state(&canonical.project_id)?),
                sequence: canonical.sequence,
            }),
            _ => Err(DispatchError::CommandFailed(
                "project command requires the Project writer".into(),
            )),
        }
    }

    pub(super) fn execute_project(
        &self,
        writer: &mut ProjectWriter<'_>,
        command: ProjectCommand,
        canonical: &riffra_core::CanonicalState,
    ) -> Result<DispatchResult, DispatchError> {
        let sequence = canonical.sequence;
        let output = match command {
            ProjectCommand::ProjectList(_) => {
                ControlOutput::ProjectState(self.project_state(&canonical.project_id)?)
            }
            ProjectCommand::ProjectCreate(params) => {
                let summary = self
                    .project_store
                    .as_ref()
                    .create(params.name, writer.source())
                    .map_err(|error| error.to_string())?;
                return self.activate_project(writer, &summary.project_id);
            }
            ProjectCommand::ProjectOpen(params) => {
                return self.activate_project(writer, &params.project_id);
            }
            ProjectCommand::ProjectDelete(params) => {
                self.project_store
                    .as_ref()
                    .delete(&params.project_id)
                    .map_err(|error| error.to_string())?;
                ControlOutput::ProjectState(self.project_state(&canonical.project_id)?)
            }
            ProjectCommand::ProjectRename(params) => {
                let committed = writer.commit(|mut app| {
                    app.update_session_settings(SessionSettingsPatch {
                        project_name: Some(Some(params.name)),
                        ..Default::default()
                    })
                })?;
                let sequence = committed.snapshot.canonical.sequence;
                self.publish_standalone(committed);
                return Ok(DispatchResult {
                    output: ControlOutput::ProjectState(self.project_state(&canonical.project_id)?),
                    sequence,
                });
            }
            ProjectCommand::ProjectImportScore(params) => {
                let mut imported = riffra_score::score_yaml::import::import(
                    &params,
                    self.library(),
                    &self.built_in_instruments,
                    &self.engine,
                    &self.sonalloy,
                )
                .map_err(|error| {
                    DispatchError::invalid_request_with_details(error.message, error.details)
                })?;
                if imported.source_changed() {
                    return Err(DispatchError::InvalidRequest {
                        message:
                            "the Score file or a referenced file changed before it could be applied"
                                .into(),
                        details: Some(serde_json::json!({
                            "domain": "score",
                            "kind": "scoreSourceChanged",
                                "path": imported
                                    .session
                                    .score_source
                                    .as_ref()
                                    .and_then(|source| source.path.clone()),
                        })),
                    });
                }
                let summary = self
                    .project_store
                    .as_ref()
                    .create_from_session(
                        &imported.session,
                        &riffra_core::WorkState::for_song(&imported.session),
                        &CommitSource::new(Origin::ScoreFile, "score.import"),
                    )
                    .map_err(|error| error.to_string())?;
                let result = self.activate_project(writer, &summary.project_id);
                if result.is_ok() {
                    imported.retain();
                } else if let Err(error) = self.project_store.as_ref().delete(&summary.project_id) {
                    tracing::warn!(%error, "score project cleanup failed");
                }
                return result;
            }
            ProjectCommand::ProjectRebuildScore(params) => {
                let current = writer.project().core.canonical_state();
                let rebuilt = riffra_score::score_yaml::import::rebuild(
                    &current.session,
                    params.path.as_deref(),
                    &params.bindings,
                    self.library(),
                    &self.built_in_instruments,
                    &self.engine,
                    &self.sonalloy,
                )
                .map_err(|failure| {
                    DispatchError::invalid_request_with_details(
                        failure.error.message,
                        failure.error.details,
                    )
                })?;
                return self.accept_score_rebuild(writer, current, rebuilt, "score.rebuild");
            }
            ProjectCommand::ProjectRestoreScore(_) => {
                let committed = restore_score(
                    writer,
                    self.library(),
                    &self.built_in_instruments,
                    &self.engine,
                    &self.sonalloy,
                )?;
                let Committed {
                    snapshot,
                    value,
                    previous_session,
                } = committed;
                let sequence = snapshot.canonical.sequence;
                self.publish_standalone(Committed {
                    snapshot,
                    value: (),
                    previous_session,
                });
                return Ok(DispatchResult {
                    output: ControlOutput::ScoreRestore(value.restore),
                    sequence,
                });
            }
            ProjectCommand::ProjectExportScore(params) => {
                let current = writer.project().core.canonical_state();
                if params.link && already_linked(&current.session) {
                    return Err(already_linked_error());
                }
                let plan = riffra_score::score_yaml::export::plan(
                    &current.session,
                    &params.path,
                    self.library(),
                    &self.built_in_instruments,
                    &self.engine,
                )
                .map_err(export_error)?;
                if !params.link {
                    let path = plan.write().map_err(export_error)?;
                    return Ok(DispatchResult {
                        output: ControlOutput::ScoreExport(riffra_api::output::ScoreExport {
                            path: path.to_string_lossy().into_owned(),
                            omissions: plan.omissions,
                            link: None,
                        }),
                        sequence: current.sequence,
                    });
                }
                if !plan.omissions.is_empty() {
                    return Err(omissions_error(&plan.omissions));
                }
                let path = plan.write().map_err(export_error)?;
                let linked = plan.linked_session(&current.session);
                let rebuilt = riffra_score::score_yaml::import::link(
                    &linked,
                    &path,
                    self.library(),
                    &self.built_in_instruments,
                    &self.engine,
                    &self.sonalloy,
                )
                .map_err(|error| {
                    DispatchError::invalid_request_with_details(error.message, error.details)
                })?;
                let mut result =
                    self.accept_score_rebuild(writer, current, rebuilt, "score.link")?;
                let ControlOutput::ScoreRebuild(rebuild) = result.output else {
                    unreachable!("score rebuild returns a rebuild result")
                };
                result.output = ControlOutput::ScoreExport(riffra_api::output::ScoreExport {
                    path: path.to_string_lossy().into_owned(),
                    omissions: Vec::new(),
                    link: Some(rebuild),
                });
                return Ok(result);
            }
            ProjectCommand::ProjectImport(params) => {
                let (session, work) = crate::projects::import(self.library(), &params.path)?;
                let summary = self
                    .project_store
                    .as_ref()
                    .create_from_session(&session, &work, writer.source())
                    .map_err(|error| error.to_string())?;
                return self.activate_project(writer, &summary.project_id);
            }
            ProjectCommand::ProjectScoreWritePluginState(params) => {
                ControlOutput::ScoreFileWritten(
                    riffra_score::score_yaml::song_folder::write_plugin_state(
                        &canonical.session,
                        self.library(),
                        &params,
                    )
                    .map_err(song_file_error)?,
                )
            }
            ProjectCommand::ProjectScoreWriteAudio(params) => ControlOutput::ScoreAudioWritten(
                riffra_score::score_yaml::song_folder::write_audio(
                    &canonical.session,
                    self.library(),
                    &params,
                )
                .map_err(song_file_error)?,
            ),
            ProjectCommand::MusicExportMidi(params) => ControlOutput::MidiExport(
                crate::projects::export_midi(&canonical.session, &params)?,
            ),
            ProjectCommand::ProjectExportVisual(params) => {
                ControlOutput::VisualExport(riffra_score::visual::export(
                    &canonical.session,
                    &canonical.work,
                    &self.showcase_resources_root,
                    &self.instrument_definitions(),
                    &params,
                )?)
            }
            ProjectCommand::ProjectExportEvents(params) => {
                ControlOutput::EventsExport(crate::projects::export_events(
                    &canonical.session,
                    &canonical.work,
                    &self.instrument_definitions(),
                    &params,
                )?)
            }
            ProjectCommand::ProjectVisualSnapshot(_) => ControlOutput::VisualSnapshot(
                riffra_score::visual::snapshot_optional(&canonical.session, &canonical.work)
                    .map_err(|error| DispatchError::CommandFailed(error.to_string()))?,
            ),
            ProjectCommand::ProjectExport(params) => {
                ControlOutput::ProjectExport(crate::projects::export(
                    self.library(),
                    &canonical.session,
                    &canonical.work,
                    now_ms(),
                    &params.output,
                )?)
            }
        };
        Ok(DispatchResult { output, sequence })
    }

    /// Commits one rebuilt Score candidate and reports the synchronization.
    fn accept_score_rebuild(
        &self,
        writer: &mut ProjectWriter<'_>,
        current: riffra_core::CanonicalState,
        mut rebuilt: riffra_score::score_yaml::import::ScoreOutcome,
        action: &str,
    ) -> Result<DispatchResult, DispatchError> {
        let changed = rebuilt.changed;
        let yaml_changed = rebuilt.yaml_changed;
        let link_changed = rebuilt.link_changed;
        let diagnostics = rebuilt.diagnostics.clone();
        let path = rebuilt
            .session
            .score_source
            .as_ref()
            .and_then(|source| source.path.clone());
        let result = |sequence: u64, residual| ScoreRebuild {
            project_id: current.project_id.clone(),
            changed,
            yaml_changed,
            link_changed,
            sequence,
            path: path.clone(),
            diagnostics: diagnostics.clone(),
            residual,
        };
        if rebuilt.source_changed() {
            return Err(DispatchError::InvalidRequest {
                message: "the linked Score file changed before it could be applied".into(),
                details: Some(serde_json::json!({
                    "domain": "score",
                    "kind": "scoreSourceChanged",
                    "path": path,
                })),
            });
        }
        let Some(candidate) = rebuilt.candidate(&current.session) else {
            if current.history.score_base.as_ref() == Some(&current.history.head) {
                return Ok(DispatchResult {
                    output: ControlOutput::ScoreRebuild(result(current.sequence, None)),
                    sequence: current.sequence,
                });
            }
            let committed = writer.commit(|mut app| app.adopt_head_as_score_base())?;
            let sequence = committed.snapshot.canonical.sequence;
            let residual = riffra_score::score_yaml::locate::residual_history_diff(
                &current,
                &committed.snapshot.canonical,
            )
            .map_err(|error| DispatchError::CommandFailed(error.to_string()))?;
            let output = ControlOutput::ScoreRebuild(result(sequence, residual));
            self.publish_standalone(committed);
            return Ok(DispatchResult { output, sequence });
        };
        let committed = writer
            .commit(|mut app| app.commit_score(candidate, action))
            .map_err(|error| DispatchError::CommandFailed(error.to_string()))?;
        if changed {
            rebuilt.retain();
        }
        let sequence = committed.snapshot.canonical.sequence;
        let residual = riffra_score::score_yaml::locate::residual_history_diff(
            &current,
            &committed.snapshot.canonical,
        )
        .map_err(|error| DispatchError::CommandFailed(error.to_string()))?;
        let output = ControlOutput::ScoreRebuild(result(sequence, residual));
        self.publish_standalone(committed);
        Ok(DispatchResult { output, sequence })
    }

    fn activate_project(
        &self,
        writer: &mut ProjectWriter<'_>,
        project_id: &str,
    ) -> Result<DispatchResult, DispatchError> {
        let previous_project_id = writer.project().core.canonical_state().project_id;
        self.project_store
            .as_ref()
            .stop_project_cleanup(&previous_project_id)
            .map_err(|error| DispatchError::CommandFailed(error.to_string()))?;
        let prepared = crate::projects::prepare(self.project_store.as_ref(), project_id)
            .map_err(DispatchError::CommandFailed)?;
        let next = OpenProject {
            storage: prepared.storage,
            recovered: prepared.loaded.recovered,
            core: riffra_core::AppCore::open(
                project_id.into(),
                prepared.loaded,
                writer.project().core.snapshot().sequence + 1,
            ),
        };
        let recovered = next.recovered;
        let previous_session = writer.project().core.snapshot().session.clone();
        self.project_store
            .as_ref()
            .write_workspace(project_id)
            .map_err(|error| error.to_string())?;
        writer.replace(next);
        let snapshot = self.core.cell().read();
        let canonical = snapshot.canonical.clone();
        self.publish_standalone(Committed {
            snapshot,
            value: (),
            previous_session,
        });
        let sequence = canonical.sequence;
        Ok(DispatchResult {
            output: ControlOutput::ProjectActivation(ProjectActivationResult {
                project_state: prepared.project_state,
                canonical: crate::client_state::canonical_state(canonical),
                recovered,
            }),
            sequence,
        })
    }
}

/// A Score file restored from the head revision and the warnings its rebuild reported.
pub(crate) struct ScoreRestoreOutcome {
    pub(crate) restore: ScoreRestore,
    /// Files the restored Score is built from.
    pub(crate) inputs: ScoreInputs,
    pub(crate) diagnostics: Vec<ScoreDiagnostic>,
}

/// Writes the head revision's Score body back to the linked Score file and
/// makes the head the score base.
///
/// The caller holds the Project's write permission, so the Score watcher
/// cannot judge a file that is being replaced.
pub(crate) fn restore_score(
    writer: &mut ProjectWriter<'_>,
    library_db: &riffra_host::LibraryDb,
    built_in_instruments: &BuiltInInstrumentCatalog,
    engine: &Path,
    sonalloy: &Path,
) -> Result<Committed<ScoreRestoreOutcome>, DispatchError> {
    let (current, score_base_yaml) = {
        let project = writer.project();
        (
            project.core.canonical_state(),
            project.core.score_base_yaml(),
        )
    };
    let Some(path) = current
        .session
        .score_source
        .as_ref()
        .and_then(|source| source.path.clone())
    else {
        return Err(restore_refused(
            "scoreUnlinked",
            "the active Project is not linked to a Score file",
            None,
        ));
    };
    if current.history.head.origin != Origin::ScoreFile {
        return Err(restore_refused(
            "headNotFromScore",
            "the Project is not at a revision built from the Score file",
            Some(&path),
        ));
    }
    if current.history.score_base.as_ref() == Some(&current.history.head) {
        return Err(restore_refused(
            "scoreAlreadySynced",
            "the Project already matches its linked Score file",
            Some(&path),
        ));
    }
    let yaml = current
        .session
        .score_source
        .as_ref()
        .expect("a linked Project stores its Score body")
        .yaml
        .as_ref();
    let file = std::fs::read_to_string(&path).map_err(|error| {
        DispatchError::CommandFailed(format!(
            "the linked Score file could not be read: {path}: {error}"
        ))
    })?;
    if score_base_yaml.as_deref() != Some(file.as_str()) {
        return Err(restore_refused(
            "scoreFileChanged",
            "the linked Score file was changed outside Riffra",
            Some(&path),
        ));
    }
    let rebuilt = riffra_score::score_yaml::import::rebuild_from_text(
        &current.session,
        yaml,
        library_db,
        built_in_instruments,
        engine,
        sonalloy,
    )
    .map_err(|error| DispatchError::invalid_request_with_details(error.message, error.details))?;
    if rebuilt.changed || rebuilt.inputs_changed {
        return Err(restore_refused(
            "scoreDependenciesChanged",
            "the linked Score file would rebuild to a different song",
            Some(&path),
        ));
    }
    let diagnostics = rebuilt.diagnostics.clone();
    let mut inputs = rebuilt.inputs().clone();
    // The rebuild is only a check; dropping it discards the resources it staged.
    drop(rebuilt);
    let revision = current.history.head.number;
    riffra_host::write_atomic(Path::new(&path), yaml.as_bytes()).map_err(|error| {
        DispatchError::CommandFailed(format!(
            "the linked Score file could not be written: {path}: {error}"
        ))
    })?;
    inputs.extend(inputs.observe([Path::new(&path)]));
    let committed = writer
        .commit(|mut app| app.adopt_head_as_score_base())
        .map_err(|error| DispatchError::CommandFailed(error.to_string()))?;
    Ok(Committed {
        snapshot: committed.snapshot,
        previous_session: committed.previous_session,
        value: ScoreRestoreOutcome {
            restore: ScoreRestore { path, revision },
            inputs,
            diagnostics,
        },
    })
}

fn already_linked(session: &riffra_core::CreativeSession) -> bool {
    session
        .score_source
        .as_ref()
        .is_some_and(|source| source.path.is_some())
}

fn already_linked_error() -> DispatchError {
    DispatchError::InvalidRequest {
        message: "the active Project is already linked to a Score file".into(),
        details: Some(serde_json::json!({
            "domain": "score",
            "kind": "scoreExportLinked",
        })),
    }
}

fn export_error(error: riffra_score::score_yaml::export::ExportError) -> DispatchError {
    DispatchError::invalid_request_with_details(error.message, error.details)
}

/// Maps a refused or failed Score file write to a command result.
fn song_file_error(error: riffra_score::score_yaml::song_folder::SongFileError) -> DispatchError {
    let details = error
        .kind()
        .map(|kind| serde_json::json!({"domain": "score", "kind": kind}));
    let message = error.to_string();
    if error.is_refusal() {
        DispatchError::InvalidRequest { message, details }
    } else {
        DispatchError::CommandFailed(message)
    }
}

fn restore_refused(kind: &str, message: &str, path: Option<&str>) -> DispatchError {
    DispatchError::invalid_request_with_details(
        message,
        serde_json::json!({"domain": "score", "kind": kind, "path": path}),
    )
}

fn omissions_error(omissions: &[riffra_api::output::ScoreExportOmission]) -> DispatchError {
    let subjects = omissions
        .iter()
        .map(|omission| omission.subject.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    DispatchError::invalid_request_with_details(
        format!("the Score cannot express this Project: {subjects}"),
        serde_json::json!({
            "domain": "score",
            "kind": "scoreExportOmissions",
            "omissions": omissions,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::super::Dispatcher;
    use crate::test_support::{command as request, output_value};
    use riffra_host::ProjectStore;
    use serde_json::{Value, json};

    fn session(dispatcher: &Dispatcher) -> riffra_core::CreativeSession {
        let state = dispatcher
            .dispatch(request("session.get", json!({})))
            .unwrap();
        match state.output {
            riffra_api::ControlOutput::Session(view) => view.session,
            output => panic!("expected the canonical session, got {output:?}"),
        }
    }

    #[test]
    fn export_score_links_an_unlinked_project_and_keeps_track_identity() {
        use crate::test_support::{mutated_session, output_type};

        let root = std::env::temp_dir().join(format!(
            "riffra-score-export-link-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let created = dispatcher
            .dispatch(request("track.add", json!({"name":"Take","kind":"audio"})))
            .unwrap();
        let before = mutated_session(&created);
        let track = before.arrangement.tracks[0].clone();

        let folder = root.join("song");
        let link = dispatcher
            .dispatch(request(
                "project.export-score",
                json!({"path": folder, "link": true}),
            ))
            .unwrap();

        assert_eq!(output_type(&link), "scoreExport");
        let value = output_value(&link);
        assert!(folder.join("score.yaml").is_file());
        assert_eq!(value["link"]["changed"], true);
        assert!(value["link"]["sequence"].as_u64().unwrap() > before.arrangement.revision);
        let linked = session(&dispatcher);
        assert_eq!(linked.arrangement.tracks.len(), 1);
        assert_eq!(linked.arrangement.tracks[0].id, track.id);
        assert_eq!(linked.arrangement.tracks[0].name, track.name);
        assert!(linked.score_source.as_ref().unwrap().path.is_some());

        let again = dispatcher.dispatch(request(
            "project.export-score",
            json!({"path": root.join("second"), "link": true}),
        ));
        assert!(again.is_err(), "a linked Project owns its Score file");
        assert!(!root.join("second").exists());
    }

    #[test]
    fn export_score_without_link_leaves_the_project_unchanged() {
        use crate::test_support::output_type;

        let root = std::env::temp_dir().join(format!(
            "riffra-score-export-plain-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        dispatcher
            .dispatch(request("track.add", json!({"name":"Take","kind":"audio"})))
            .unwrap();
        let folder = root.join("song");
        let exported = dispatcher
            .dispatch(request("project.export-score", json!({"path": folder})))
            .unwrap();
        assert_eq!(output_type(&exported), "scoreExport");
        assert!(folder.join("score.yaml").is_file());
        assert!(session(&dispatcher).score_source.is_none());
    }

    #[test]
    fn export_score_reports_unrepresentable_performance_and_refuses_link() {
        let root = std::env::temp_dir().join(format!(
            "riffra-score-export-keyswitch-{}",
            riffra_core::new_instance_id()
        ));
        let resources = root.join("resources");
        std::fs::create_dir_all(resources.join("01-keys")).unwrap();
        std::fs::write(
            resources.join("01-keys/definition.json"),
            r#"{"metadata":{"name":"Keys"},"layers":[{"id":"main","trigger":{"event":"note_on","key_min":60,"key_max":60,"velocity_min":1,"velocity_max":127}}]}"#,
        )
        .unwrap();
        std::fs::write(
            resources.join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[{"id":"01-keys","name":"Keys","author":"Riffra","description":"Keys","category":"Keys","tags":["test"],"recommendedRange":{"minMidi":36,"maxMidi":84},"preview":{"tempoBpm":120,"ticksPerBeat":480,"timeSignature":{"numerator":4,"denominator":4},"lengthTicks":1920,"notes":[{"tick":0,"durationTicks":480,"note":48,"velocity":100}]},"definitionPath":"01-keys/definition.json","resourceBasePath":"01-keys"}]}"#,
        )
        .unwrap();
        let dispatcher = Dispatcher::open(root.clone(), resources, root.clone()).unwrap();
        dispatcher
            .dispatch(request(
                "track.add",
                json!({"name":"Keys","kind":"instrument"}),
            ))
            .unwrap();
        let track_id = session(&dispatcher).arrangement.tracks[0].id.clone();
        dispatcher
            .dispatch(request(
                "instrument.apply",
                json!({"trackId":track_id,"instrumentId":"builtin:01-keys"}),
            ))
            .unwrap();
        dispatcher
            .dispatch(request(
                "clip.midi.create",
                json!({"trackId":track_id,"startTick":0,"durationTicks":1920,"name":"Keys"}),
            ))
            .unwrap();
        let clip_id = session(&dispatcher).arrangement.midi_clips[0].id.clone();
        dispatcher
            .dispatch(request(
                "clip.midi.instrument-event.add",
                json!({
                    "clipId": clip_id,
                    "tick": 480,
                    "kind": {"type":"keySwitch","note":24,"mode":"latch","down":true},
                }),
            ))
            .unwrap();
        dispatcher
            .dispatch(
                request(
                    "clip.midi.note.add",
                    json!({"clipId":clip_id,"pitch":60,"startTick":0,"durationTicks":480,"velocity":100,"channel":10}),
                ))
            .unwrap();
        let before = session(&dispatcher);
        let folder = root.join("song");
        let error = dispatcher
            .dispatch(request(
                "project.export-score",
                json!({"path": folder, "link": true}),
            ))
            .unwrap_err();
        let crate::dispatcher::DispatchError::InvalidRequest {
            details: Some(details),
            ..
        } = error
        else {
            panic!("expected an omission error, got {error:?}");
        };
        assert_eq!(details["kind"], "scoreExportOmissions");
        let omissions = details["omissions"].as_array().expect("omissions");
        assert!(
            omissions.iter().any(|omission| {
                omission["subject"]
                    .as_str()
                    .is_some_and(|subject| subject.contains("key switch 24"))
            }),
            "{details}"
        );
        assert!(
            omissions.iter().any(|omission| {
                omission["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("channel 10"))
            }),
            "{details}"
        );
        assert!(!folder.exists());
        let after = session(&dispatcher);
        assert_eq!(after.arrangement.revision, before.arrangement.revision);
        assert!(after.score_source.is_none());
    }

    fn kit_export_dispatcher(label: &str) -> (Dispatcher, std::path::PathBuf) {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };

        let root = std::env::temp_dir().join(format!(
            "riffra-score-export-{label}-{}",
            riffra_core::new_instance_id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let plugin = root.join("Drums.vst3");
        std::fs::create_dir_all(&plugin).unwrap();
        riffra_catalog::plugins::catalog::save(
            &root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![PluginEntry {
                    id: "Drums".into(),
                    name: "Drums".into(),
                    vendor: None,
                    version: None,
                    identifier: Some("Drums-class".into()),
                    format: PluginFormat::Vst3,
                    role: Some(PluginRole::Instrument),
                    path: plugin.to_string_lossy().into_owned(),
                    bundle: true,
                    modified_at_ms: None,
                    scan_state: PluginScanState::Validated,
                    realtime_warm_up_seconds: None,
                    plays_own_score: false,
                }],
                issues: Vec::new(),
            },
        )
        .unwrap();
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let score = root.join("kit.yaml");
        std::fs::write(
            &score,
            r#"{
                "meta":{"title":"Kit","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
                "form":[{"section":"verse","bars":1,"tonic":"C"}],
                "sections":{"verse":{"drums":"beat","parts":{"main":{"instrument":"lead","phrase":"theme"}}}},
                "phrases":{"theme":["1:16"]},
                "drums":{"beat":{"kick":["x..............."]}},
                "instruments":{"kick":{"kit":"drums","trigger_note_midi":36},"lead":{"source":{"vst3":{"plugin":"Drums"}}}},
                "kits":{"drums":{"source":{"vst3":{"plugin":"Drums"}}}}
            }"#,
        )
        .unwrap();
        dispatcher
            .dispatch(request("project.import-score", json!({"path": score})))
            .unwrap();
        let mut canonical = session(&dispatcher);
        canonical.score_source = None;
        let _ = dispatcher
            .core
            .cell()
            .write(crate::test_support::commit_source())
            .commit(|mut app| app.commit_score(canonical, "score.rebuild"))
            .unwrap();
        (dispatcher, root)
    }

    fn assert_kit_export_refused(
        dispatcher: &Dispatcher,
        root: &std::path::Path,
        subject: &str,
        message: &str,
    ) {
        let before = session(dispatcher);
        let folder = root.join("song");
        let error = dispatcher
            .dispatch(request(
                "project.export-score",
                json!({"path": folder, "link": true}),
            ))
            .unwrap_err();
        let crate::dispatcher::DispatchError::InvalidRequest {
            details: Some(details),
            ..
        } = error
        else {
            panic!("expected an omission error, got {error:?}");
        };
        assert_eq!(details["kind"], "scoreExportOmissions");
        assert!(
            details["omissions"].as_array().is_some_and(|omissions| {
                omissions.iter().any(|omission| {
                    omission["subject"]
                        .as_str()
                        .is_some_and(|candidate| candidate.contains(subject))
                        && omission["message"]
                            .as_str()
                            .is_some_and(|candidate| candidate.contains(message))
                })
            }),
            "{details}"
        );
        assert!(!folder.exists());
        let after = session(dispatcher);
        assert_eq!(after.arrangement.revision, before.arrangement.revision);
        assert!(after.score_source.is_none());
    }

    #[test]
    fn export_score_reports_a_bypassed_kit_and_refuses_link() {
        let (dispatcher, root) = kit_export_dispatcher("bypassed-kit");
        let mut canonical = session(&dispatcher);
        let kit = canonical
            .arrangement
            .tracks
            .iter_mut()
            .find(|track| {
                track
                    .score_instrument
                    .as_deref()
                    .is_some_and(|id| id.starts_with("kit:"))
            })
            .expect("the Score has a kit track");
        kit.instrument
            .as_mut()
            .expect("the kit has an instrument")
            .bypassed = true;
        let _ = dispatcher
            .core
            .cell()
            .write(crate::test_support::commit_source())
            .commit(|mut app| app.commit_score(canonical, "score.rebuild"))
            .unwrap();

        assert_kit_export_refused(&dispatcher, &root, "instrument", "bypassed");
    }

    #[test]
    fn export_score_reports_an_unassigned_kit_and_refuses_link() {
        let (dispatcher, root) = kit_export_dispatcher("unassigned-kit");
        let mut canonical = session(&dispatcher);
        let kit = canonical
            .arrangement
            .tracks
            .iter_mut()
            .find(|track| {
                track
                    .score_instrument
                    .as_deref()
                    .is_some_and(|id| id.starts_with("kit:"))
            })
            .expect("the Score has a kit track");
        kit.instrument = None;
        let _ = dispatcher
            .core
            .cell()
            .write(crate::test_support::commit_source())
            .commit(|mut app| app.commit_score(canonical, "score.rebuild"))
            .unwrap();

        assert_kit_export_refused(&dispatcher, &root, "track", "no instrument");
        let canonical = session(&dispatcher);
        let lead = canonical
            .arrangement
            .tracks
            .iter()
            .find(|track| track.score_instrument.as_deref() == Some("lead"))
            .expect("the normal track stays in the Project");
        assert!(lead.instrument.is_some());
    }

    #[test]
    fn midi_export_uses_clip_or_track_origin() {
        use crate::test_support::mutated_session;
        let root = std::env::temp_dir().join(format!(
            "riffra-midi-export-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let track = dispatcher
            .dispatch(request(
                "track.add",
                json!({"name":"Voice","kind":"instrument"}),
            ))
            .unwrap();
        let track_id = mutated_session(&track).arrangement.tracks[0].id.clone();
        let clip = dispatcher
            .dispatch(request(
                "clip.midi.create",
                json!({"trackId":track_id,"startTick":960,"durationTicks":1920,"name":"Voice"}),
            ))
            .unwrap();
        let clip_id = mutated_session(&clip).arrangement.midi_clips[0].id.clone();
        dispatcher.dispatch(request("clip.midi.note.add", json!({"clipId":clip_id,"pitch":60,"startTick":240,"durationTicks":480,"velocity":100,"channel":1,"lyric":"き"}))).unwrap();
        for (scope, expected) in [
            (json!({"clipId":clip_id}), 240),
            (json!({"trackId":track_id}), 1200),
        ] {
            let path = root.join(format!("{expected}.mid"));
            let mut params = scope;
            params["output"] = json!(path);
            let output = dispatcher
                .dispatch(request("music.export-midi", params))
                .unwrap();
            assert_eq!(output_value(&output)["noteCount"], 1);
            let (_, notes, _) =
                riffra_host::parse_smf(&std::fs::read(&path).unwrap(), None).unwrap();
            assert_eq!(notes[0].start_tick.0, expected);
            assert_eq!(notes[0].lyric.as_deref(), Some("き"));
        }
        let second = dispatcher
            .dispatch(request(
                "clip.midi.create",
                json!({"trackId":track_id,"startTick":1200,"durationTicks":1920,"name":"Second"}),
            ))
            .unwrap();
        let second_id = mutated_session(&second).arrangement.midi_clips[1]
            .id
            .clone();
        dispatcher.dispatch(request("clip.midi.note.add", json!({"clipId":second_id,"pitch":60,"startTick":100,"durationTicks":240,"velocity":100,"channel":1}))).unwrap();
        let path = root.join("1200.mid");
        let existing = std::fs::read(&path).unwrap();
        let result = dispatcher.dispatch(request(
            "music.export-midi",
            json!({"trackId":track_id,"output":path}),
        ));
        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), existing);

        dispatcher.dispatch(request("clip.midi.note.add", json!({"clipId":clip_id,"pitch":60,"startTick":300,"durationTicks":240,"velocity":100,"channel":1}))).unwrap();
        let path = root.join("overlap.mid");
        let result = dispatcher.dispatch(request(
            "music.export-midi",
            json!({"clipId":clip_id,"output":path}),
        ));
        assert!(result.is_err());
        assert!(!path.exists());
        drop(dispatcher);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Reads an exported line at `t`, turning Hz back into the normalized value of its parameter.
    fn automation_at(line: &Value, t: f64) -> f64 {
        let normalized = |value: f64| match line["unit"].as_str().unwrap() {
            "hz" => riffra_core::InternalEffectCatalog::spec(
                riffra_core::InternalEffectType::from_kind_and_mode("compressor", Some("clean"))
                    .unwrap(),
            )
            .parameter("sc_freq_hz")
            .unwrap()
            .to_normalized(&riffra_core::InternalParamValue::Number(value))
            .unwrap(),
            _ => value,
        };
        let gain = |db: f64| 10.0_f64.powf(db / 20.0);
        let points = line["points"].as_array().unwrap();
        let at = |index: usize| {
            let point = &points[index];
            (
                point["t"].as_f64().unwrap(),
                point["value"].as_f64().unwrap(),
            )
        };
        // The exported times are exact; the evaluated samples are rounded.
        let next = points.partition_point(|point| point["t"].as_f64().unwrap() <= t + 1e-9);
        let (t0, v0) = at(next.saturating_sub(1));
        if next == 0 || next == points.len() {
            return normalized(v0);
        }
        let (t1, v1) = at(next);
        let x = (t - t0) / (t1 - t0);
        normalized(match line["interpolation"].as_str().unwrap() {
            "step" => v0,
            "log2" => v0 * (v1 / v0).powf(x),
            "amplitude" => 20.0 * (gain(v0) + (gain(v1) - gain(v0)) * x).log10(),
            other => panic!("unexpected interpolation {other}"),
        })
    }

    #[test]
    fn visual_export_writes_the_project_and_is_byte_stable() {
        use crate::test_support::{mutated_session, output_type};

        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-visual-export-{}",
            riffra_core::new_instance_id()
        ));
        let resources = root.join("resources");
        std::fs::create_dir_all(resources.join("01-keys")).unwrap();
        std::fs::write(
            resources.join("01-keys/definition.json"),
            r#"{"metadata":{"name":"Keys"},"layers":[{"id":"main","trigger":{"event":"note_on","key_min":0,"key_max":127,"velocity_min":1,"velocity_max":127}}]}"#,
        )
        .unwrap();
        std::fs::write(
            resources.join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[{"id":"01-keys","name":"Keys","author":"Riffra","description":"Keys","category":"Keys","tags":["test"],"recommendedRange":{"minMidi":21,"maxMidi":108},"preview":{"tempoBpm":120,"ticksPerBeat":480,"timeSignature":{"numerator":4,"denominator":4},"lengthTicks":1920,"notes":[{"tick":0,"durationTicks":480,"note":60,"velocity":100}]},"definitionPath":"01-keys/definition.json","resourceBasePath":"01-keys"}]}"#,
        )
        .unwrap();
        let showcase = root.join("showcase");
        std::fs::create_dir_all(&showcase).unwrap();
        std::fs::write(showcase.join("visual-renderer.js"), b"export {};").unwrap();
        let dispatcher = Dispatcher::open(root.clone(), resources, showcase).unwrap();
        let created = dispatcher
            .dispatch(request(
                "track.add",
                json!({"name":"Keys","kind":"instrument"}),
            ))
            .unwrap();
        let track_id = mutated_session(&created).arrangement.tracks[0].id.clone();
        dispatcher
            .dispatch(request(
                "instrument.apply",
                json!({"trackId":track_id,"instrumentId":"builtin:01-keys"}),
            ))
            .unwrap();
        let created = dispatcher
            .dispatch(request(
                "clip.midi.create",
                json!({"trackId":track_id,"startTick":0,"durationTicks":1920,"name":"Keys"}),
            ))
            .unwrap();
        let clip_id = mutated_session(&created).arrangement.midi_clips[0]
            .id
            .clone();
        dispatcher
            .dispatch(request(
                "clip.midi.note.add",
                json!({"clipId":clip_id,"pitch":60,"startTick":480,"durationTicks":960,"velocity":100,"channel":1}),
            ))
            .unwrap();
        dispatcher
            .dispatch(request("project.rename", json!({"name":"Visual"})))
            .unwrap();
        for kind in [
            json!({"type":"modWheel","value":0.5}),
            json!({"type":"pitchBend","value":-0.25}),
        ] {
            dispatcher
                .dispatch(request(
                    "clip.midi.instrument-event.add",
                    json!({"clipId":clip_id,"tick":480,"kind":kind}),
                ))
                .unwrap();
        }
        let added = dispatcher
            .dispatch(request(
                "effect.add",
                json!({"owner":{"kind":"track","id":track_id},"native":{"effectType":{"kind":"compressor","mode":"clean"}}}),
            ))
            .unwrap();
        let device_id = mutated_session(&added).arrangement.tracks[0].effects[0]
            .id
            .clone();
        let targets = [
            (
                json!({"kind":"trackMix","trackId":track_id,"parameter":"volume"}),
                json!({"linearAmplitude":{"durationSeconds":0.3}}),
                [-3.0, -12.0, 0.0],
            ),
            (
                json!({"kind":"trackMix","trackId":track_id,"parameter":"pan"}),
                json!("step"),
                [-1.0, 0.5, 0.0],
            ),
            (
                json!({"kind":"deviceParameter","deviceId":device_id,"parameterId":"sc_freq_hz"}),
                json!("linear"),
                [0.0, 1.0, 0.5],
            ),
        ];
        for (target, interpolation, values) in &targets {
            let points = [0, 480, 960]
                .into_iter()
                .zip(values)
                .map(|(tick, value)| json!({"id":tick.to_string(),"tick":tick,"value":value}))
                .collect::<Vec<_>>();
            dispatcher
                .dispatch(request(
                    "automation.set",
                    json!({"target":target,"interpolation":interpolation,"points":points}),
                ))
                .unwrap();
        }
        let folder = root.join("visual");
        let staging_leftovers = || {
            std::fs::read_dir(&root)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .filter(|name| name.to_string_lossy().starts_with(".riffra-visual-export-"))
                .collect::<Vec<_>>()
        };

        // Act
        let exported = dispatcher
            .dispatch(request("project.export-visual", json!({"path": folder})))
            .unwrap();
        let bytes = std::fs::read(folder.join("visual.json")).unwrap();
        let mut snapshot: Value = serde_json::from_slice(&bytes).unwrap();
        let production = snapshot
            .as_object_mut()
            .unwrap()
            .remove("production")
            .unwrap();
        let second = root.join("visual-again");
        dispatcher
            .dispatch(request("project.export-visual", json!({"path": second})))
            .unwrap();
        let inline = dispatcher
            .dispatch(request("project.visual-snapshot", json!({})))
            .unwrap();
        assert!(staging_leftovers().is_empty());
        let again = dispatcher.dispatch(request("project.export-visual", json!({"path": folder})));

        // Assert
        assert_eq!(output_type(&exported), "visualExport");
        assert_eq!(
            output_value(&exported)["path"],
            folder.to_string_lossy().as_ref()
        );
        assert_eq!(
            std::fs::read(folder.join("visual-renderer.js")).unwrap(),
            b"export {};"
        );
        assert_eq!(snapshot["schemaVersion"], 1);
        assert_eq!(snapshot["title"], "Visual");
        assert_eq!(snapshot["durationSec"], 1.0);
        assert_eq!(snapshot["tracks"][0]["name"], "Keys");
        assert_eq!(snapshot["tracks"][0]["category"], "lead");
        assert_eq!(snapshot["tracks"][0]["notes"][0]["midi"], 60);
        assert_eq!(snapshot["tracks"][0]["notes"][0]["startSec"], 0.25);
        assert_eq!(output_type(&inline), "visualSnapshot");
        assert_eq!(output_value(&inline), snapshot);
        assert!(again.is_err());
        assert_eq!(std::fs::read(folder.join("visual.json")).unwrap(), bytes);
        assert_eq!(std::fs::read(second.join("visual.json")).unwrap(), bytes);
        let controls = &production["tracks"][0]["controls"];
        assert_eq!(
            controls,
            &json!([
                {"kind":"modWheel","initial":0.0,"interpolation":"step","points":[{"t":0.25,"value":0.5}]},
                {"kind":"pitchBend","initial":0.0,"interpolation":"step","points":[{"t":0.25,"value":-0.25}]},
            ])
        );
        for ((target, ..), line) in targets
            .iter()
            .zip(production["automation"].as_array().unwrap())
        {
            assert_eq!(&line["target"], target);
            let evaluated = dispatcher
                .dispatch(request(
                    "automation.evaluate",
                    json!({"target":target,"start":"1:1","end":"2:1","grid":"1/16","sampleRate":48000}),
                ))
                .unwrap();
            for point in output_value(&evaluated)["points"].as_array().unwrap() {
                let t = point["sample"].as_f64().unwrap() / 48_000.0;
                let expected = point["value"].as_f64().unwrap();
                let actual = automation_at(line, t);
                assert!(
                    (actual - expected).abs() < 0.001,
                    "{actual} != {expected} at {t} in {line}"
                );
            }
        }
        assert!(staging_leftovers().is_empty());
        dispatcher
            .dispatch(request("project.create", json!({"name":"Empty"})))
            .unwrap();
        let empty = dispatcher
            .dispatch(request("project.visual-snapshot", json!({})))
            .unwrap();
        assert_eq!(output_type(&empty), "visualSnapshot");
        assert_eq!(output_value(&empty), Value::Null);
        drop(dispatcher);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn project_commands_keep_containers_independent_and_switch_the_active_session() {
        let root = std::env::temp_dir().join(format!(
            "riffra-dispatcher-projects-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();

        let initial = dispatcher
            .dispatch(request("project.list", json!({})))
            .unwrap();
        let initial_id = output_value(&initial)["activeProjectId"]
            .as_str()
            .unwrap()
            .to_owned();

        let created = dispatcher
            .dispatch(request("project.create", json!({"name": "Second"})))
            .unwrap();
        let second_id = output_value(&created)["projectState"]["activeProjectId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_ne!(second_id, initial_id);
        assert_eq!(
            dispatcher
                .dispatch(request("session.get", json!({})))
                .map(|result| output_value(&result))
                .unwrap()["session"]["projectName"],
            "Second"
        );

        dispatcher
            .dispatch(request("project.open", json!({"projectId": initial_id})))
            .unwrap();
        assert_eq!(
            dispatcher
                .dispatch(request("session.get", json!({})))
                .map(|result| output_value(&result))
                .unwrap()["session"]["projectName"],
            Value::Null
        );
        assert!(
            root.join("projects")
                .join(second_id)
                .join("history.json")
                .is_file()
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn import_creates_a_new_container_and_export_uses_the_requested_path() {
        let root = std::env::temp_dir().join(format!(
            "riffra-dispatcher-import-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let initial_id = dispatcher
            .dispatch(request("project.list", json!({})))
            .map(|result| output_value(&result))
            .unwrap()["activeProjectId"]
            .as_str()
            .unwrap()
            .to_owned();
        dispatcher
            .dispatch(request("project.rename", json!({"name": "Source"})))
            .unwrap();
        let export_path = root.join("source.riffra");
        let exported = dispatcher
            .dispatch(request("project.export", json!({"output": export_path})))
            .unwrap();
        let manifest = output_value(&exported)["path"].as_str().unwrap().to_owned();
        let before = dispatcher
            .dispatch(request("project.list", json!({})))
            .map(|result| output_value(&result))
            .unwrap()["projects"]
            .as_array()
            .unwrap()
            .len();

        let imported = dispatcher
            .dispatch(request("project.import", json!({"path": manifest})))
            .unwrap();
        let imported = output_value(&imported);
        let imported_id = imported["projectState"]["activeProjectId"]
            .as_str()
            .unwrap();

        assert_eq!(
            imported["projectState"]["projects"]
                .as_array()
                .unwrap()
                .len(),
            before + 1
        );
        assert_ne!(imported_id, initial_id);
        assert!(
            root.join("projects")
                .join(imported_id)
                .join("history.json")
                .is_file()
        );
        assert_eq!(
            dispatcher
                .dispatch(request("session.get", json!({})))
                .map(|result| output_value(&result))
                .unwrap()["session"]["projectName"],
            "Source"
        );
        dispatcher
            .dispatch(request("project.open", json!({"projectId": initial_id})))
            .unwrap();
        assert_eq!(
            dispatcher
                .dispatch(request("session.get", json!({})))
                .map(|result| output_value(&result))
                .unwrap()["session"]["projectName"],
            "Source"
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn project_activation_returns_recovery_for_the_target_project_only() {
        let root = std::env::temp_dir().join(format!(
            "riffra-dispatcher-recovery-{}",
            riffra_core::new_instance_id()
        ));
        let dispatcher = Dispatcher::open(
            root.clone(),
            crate::test_support::prepare_built_in_resource_root(&root),
            root.clone(),
        )
        .unwrap();
        let initial_id = dispatcher
            .dispatch(request("project.list", json!({})))
            .map(|result| output_value(&result))
            .unwrap()["activeProjectId"]
            .as_str()
            .unwrap()
            .to_owned();
        let created = dispatcher
            .dispatch(request("project.create", json!({"name": "Recovered"})))
            .unwrap();
        let recovered_id = output_value(&created)["projectState"]["activeProjectId"]
            .as_str()
            .unwrap()
            .to_owned();

        let project_store = ProjectStore::new(riffra_host::LibraryDb::open(&root).unwrap());
        let storage = project_store.project_files(&recovered_id).unwrap();
        use riffra_core::ProjectStorage as _;
        let mut index = storage.load().unwrap().index;
        let newest = riffra_core::RevisionMeta {
            number: index.next_number,
            ..index.head().clone()
        };
        storage
            .write_revision(&newest, &riffra_core::CreativeSession::new(2))
            .unwrap();
        index.entries.push(newest);
        index.cursor += 1;
        index.next_number += 1;
        storage.write_history(&index).unwrap();
        std::fs::write(
            root.join("projects")
                .join(&recovered_id)
                .join("revisions")
                .join("2.json"),
            b"not-json",
        )
        .unwrap();

        let recovered = dispatcher
            .dispatch(request("project.open", json!({"projectId": recovered_id})))
            .unwrap();
        assert_eq!(output_value(&recovered)["recovered"], true);
        assert_eq!(
            output_value(&recovered)["canonical"]["session"]["projectName"],
            "Recovered"
        );

        let normal = dispatcher
            .dispatch(request("project.open", json!({"projectId": initial_id})))
            .unwrap();
        assert_eq!(output_value(&normal)["recovered"], false);

        let _ = std::fs::remove_dir_all(root);
    }
}
