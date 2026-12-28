use super::HostState;
use super::control::audio_error;
use super::score_watch::{Verdict, failure_diagnostics, unreadable_score};
use crate::projects;
use riffra_api::output::{HistoryDiff, ProjectActivationResult, ProjectState, ScoreRebuild};
use riffra_api::{ControlOutput, ProjectCommand};
use riffra_control::{ErrorCode, ProtocolError};
use riffra_core::{CanonicalState, CommitSource, CreativeSession, Origin};
use riffra_score::instrument::InstrumentDefinitions;
use riffra_score::score_yaml::import::ScoreOutcome;
use riffra_score::score_yaml::inputs::ScoreInputs;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

const PROJECT_EDITOR_CLOSE_TIMEOUT: Duration = Duration::from_secs(60);
/// Preparations of one explicit Score rebuild before it reports that newer
/// commits keep overtaking it.
const SCORE_REBUILD_ATTEMPTS: u32 = 3;

pub(super) fn dispatch(
    state: &HostState,
    mut context: super::control::ImmediateWriteContext<'_, '_>,
    command: ProjectCommand,
    current: &CanonicalState,
) -> Result<(ControlOutput, u64), ProtocolError> {
    match command {
        ProjectCommand::ProjectList(_) => Ok((
            ControlOutput::ProjectState(project_state(state)?),
            current.sequence,
        )),
        ProjectCommand::MusicExportMidi(params) => Ok((
            ControlOutput::MidiExport(
                projects::export_midi(&current.session, &params).map_err(command_error)?,
            ),
            current.sequence,
        )),
        ProjectCommand::ProjectVisualSnapshot(_) => Ok((
            ControlOutput::VisualSnapshot(
                riffra_score::visual::snapshot_optional(&current.session, &current.work)
                    .map_err(|error| command_error(error.to_string()))?,
            ),
            current.sequence,
        )),
        ProjectCommand::ProjectExport(params) => Ok((
            ControlOutput::ProjectExport(
                projects::export(
                    &state.library_db,
                    &current.session,
                    &current.work,
                    riffra_core::now_ms(),
                    &params.output,
                )
                .map_err(command_error)?,
            ),
            current.sequence,
        )),
        ProjectCommand::ProjectRebuildScore(_)
        | ProjectCommand::ProjectExportScore(_)
        | ProjectCommand::ProjectExportVisual(_)
        | ProjectCommand::ProjectExportEvents(_) => Err(command_error(
            "long-running Project commands require staged dispatch",
        )),
        ProjectCommand::ProjectCreate(params) => {
            let writer = context.writer();
            ensure_switch_allowed(state)?;
            state.take_pending_plugin_changes(writer)?;
            let summary = state
                .project_store
                .create(params.name, writer.source())
                .map_err(|error| command_error(error.to_string()))?;
            activate_project(state, writer, &summary.project_id)
        }
        ProjectCommand::ProjectOpen(params) => {
            let writer = context.writer();
            ensure_switch_allowed(state)?;
            state.take_pending_plugin_changes(writer)?;
            activate_project(state, writer, &params.project_id)
        }
        ProjectCommand::ProjectDelete(params) => {
            state
                .project_store
                .delete(&params.project_id)
                .map_err(|error| command_error(error.to_string()))?;
            crate::render::remove_audition_cache(&state.data_root, &params.project_id);
            let project_state = project_state(state)?;
            state
                .events
                .emit(crate::HostEvent::ProjectStateChanged(project_state.clone()));
            Ok((ControlOutput::ProjectState(project_state), current.sequence))
        }
        ProjectCommand::ProjectRename(params) => {
            let writer = context.writer();
            let committed = writer
                .commit(|mut app| {
                    app.update_session_settings(riffra_core::application::SessionSettingsPatch {
                        project_name: Some(Some(params.name)),
                        ..Default::default()
                    })
                })
                .map_err(|error| command_error(error.to_string()))?;
            let (mutation, _) =
                state.finalize_commit(committed, super::control::PublishOptions::RUNTIME);
            let project_state = project_state(state)?;
            state
                .events
                .emit(crate::HostEvent::ProjectStateChanged(project_state.clone()));
            Ok((
                ControlOutput::ProjectState(project_state),
                mutation.canonical.sequence,
            ))
        }
        ProjectCommand::ProjectImportScore(params) => {
            let writer = context.writer();
            ensure_switch_allowed(state)?;
            state.take_pending_plugin_changes(writer)?;
            let mut imported = riffra_score::score_yaml::import::import(
                &params,
                &state.library_db,
                &state.built_in_instruments,
                &state.binaries.engine,
                &state.binaries.sonalloy,
            )
            .map_err(|error| command_error(error.message).with_details(error.details))?;
            if imported.source_changed() {
                return Err(score_source_changed(score_path(&imported.session)));
            }
            let summary = state
                .project_store
                .create_from_session(
                    &imported.session,
                    &riffra_core::WorkState::for_song(&imported.session),
                    &CommitSource::new(Origin::ScoreFile, "score.import"),
                )
                .map_err(|error| command_error(error.to_string()))?;
            let result = activate_project(state, writer, &summary.project_id);
            if result.is_ok() {
                if let Some(path) = score_path(&imported.session) {
                    state.set_reflected_score(&summary.project_id, path, imported.inputs().clone());
                }
                imported.retain();
            } else if let Err(error) = state.project_store.delete(&summary.project_id) {
                tracing::warn!(%error, "score project cleanup failed");
            }
            result
        }
        ProjectCommand::ProjectRestoreScore(_) => {
            let writer = context.writer();
            ensure_recording_idle(state)?;
            let restored = crate::dispatcher::project::restore_score(
                writer,
                &state.library_db,
                &state.built_in_instruments,
                &state.binaries.engine,
                &state.binaries.sonalloy,
            )
            .map_err(|error| error.protocol_error())?;
            let canonical = restored.snapshot.canonical.clone();
            state
                .plugin_observations
                .reset_timeline(state.runtime_generation())
                .map_err(|error| command_error(error.to_string()))?;
            let (mutation, restored) =
                state.finalize_commit(restored, super::control::PublishOptions::RUNTIME);
            state.set_reflected_score(
                &canonical.project_id,
                &restored.restore.path,
                restored.inputs,
            );
            state.set_score_sync(super::state::score_sync_of(
                &canonical,
                restored.diagnostics,
            ));
            state.notify_score_watch();
            Ok((
                ControlOutput::ScoreRestore(restored.restore),
                mutation.canonical.sequence,
            ))
        }
        ProjectCommand::ProjectScoreWritePluginState(params) => Ok((
            ControlOutput::ScoreFileWritten(
                riffra_score::score_yaml::song_folder::write_plugin_state(
                    &current.session,
                    &state.library_db,
                    &params,
                )
                .map_err(song_file_error)?,
            ),
            current.sequence,
        )),
        ProjectCommand::ProjectScoreWriteAudio(params) => Ok((
            ControlOutput::ScoreAudioWritten(
                riffra_score::score_yaml::song_folder::write_audio(
                    &current.session,
                    &state.library_db,
                    &params,
                )
                .map_err(song_file_error)?,
            ),
            current.sequence,
        )),
        ProjectCommand::ProjectImport(params) => {
            let writer = context.writer();
            ensure_switch_allowed(state)?;
            state.take_pending_plugin_changes(writer)?;
            let (session, work) =
                projects::import(&state.library_db, &params.path).map_err(command_error)?;
            let summary = state
                .project_store
                .create_from_session(&session, &work, writer.source())
                .map_err(|error| command_error(error.to_string()))?;
            activate_project(state, writer, &summary.project_id)
        }
    }
}

pub(super) fn dispatch_read(
    state: &HostState,
    context: super::control::ReadContext<'_>,
    command: ProjectCommand,
) -> Result<(ControlOutput, u64), ProtocolError> {
    let current = &context.snapshot().canonical;
    match command {
        ProjectCommand::ProjectList(_) => Ok((
            ControlOutput::ProjectState(project_state(state)?),
            current.sequence,
        )),
        _ => Err(command_error("project command requires the Project writer")),
    }
}

fn instrument_definitions(state: &HostState) -> InstrumentDefinitions<'_> {
    InstrumentDefinitions::new(
        &state.built_in_instruments,
        &state.data_root,
        &state.binaries.sonalloy,
    )
}

pub(super) fn dispatch_staged(
    state: &HostState,
    command: ProjectCommand,
    current: &CanonicalState,
    source: &CommitSource,
) -> Result<(ControlOutput, u64), ProtocolError> {
    match command {
        ProjectCommand::ProjectRebuildScore(params) => {
            let result = rebuild_active_score(state, &current.project_id, &params, source)?;
            Ok((ControlOutput::ScoreRebuild(result.clone()), result.sequence))
        }
        ProjectCommand::ProjectExportScore(params) => {
            if params.link && score_path(&current.session).is_some() {
                return Err(
                    command_error("the active Project is already linked to a Score file")
                        .with_details(serde_json::json!({
                            "domain": "score",
                            "kind": "scoreExportLinked",
                        })),
                );
            }
            let plan = riffra_score::score_yaml::export::plan(
                &current.session,
                &params.path,
                &state.library_db,
                &state.built_in_instruments,
                &state.binaries.engine,
            )
            .map_err(export_error)?;
            if !params.link {
                let path = plan.write().map_err(export_error)?;
                return Ok((
                    ControlOutput::ScoreExport(riffra_api::output::ScoreExport {
                        path: path.to_string_lossy().into_owned(),
                        omissions: plan.omissions,
                        link: None,
                    }),
                    current.sequence,
                ));
            }
            if !plan.omissions.is_empty() {
                return Err(omissions_error(&plan.omissions));
            }
            let mut write = staged_score_write(state, source.clone(), current);
            write.reacquire_writer()?;
            let path = plan.write().map_err(export_error)?;
            let linked = plan.linked_session(&current.session);
            let rebuild = rebuild_score_for(
                state,
                &mut write,
                current,
                &riffra_api::params::ProjectRebuildScoreParams {
                    path: Some(path.clone()),
                    bindings: BTreeMap::new(),
                },
                true,
                Some(&linked),
            )?;
            let sequence = rebuild.sequence;
            Ok((
                ControlOutput::ScoreExport(riffra_api::output::ScoreExport {
                    path: path.to_string_lossy().into_owned(),
                    omissions: Vec::new(),
                    link: Some(rebuild),
                }),
                sequence,
            ))
        }
        ProjectCommand::ProjectExportVisual(params) => {
            let song = ensure_score_reflected(state, &current.project_id, false)?.canonical;
            Ok((
                ControlOutput::VisualExport(
                    riffra_score::visual::export(
                        &song.session,
                        &song.work,
                        &state.showcase_resources_root,
                        &instrument_definitions(state),
                        &params,
                    )
                    .map_err(command_error)?,
                ),
                song.sequence,
            ))
        }
        ProjectCommand::ProjectExportEvents(params) => Ok((
            ControlOutput::EventsExport(
                projects::export_events(
                    &current.session,
                    &current.work,
                    &instrument_definitions(state),
                    &params,
                )
                .map_err(command_error)?,
            ),
            current.sequence,
        )),
        _ => Err(command_error(
            "project command does not support staged dispatch",
        )),
    }
}
fn project_state(state: &HostState) -> Result<ProjectState, ProtocolError> {
    projects::state(
        &state.project_store,
        &state.project.read().canonical.project_id,
    )
    .map_err(command_error)
}

fn ensure_switch_allowed(state: &HostState) -> Result<(), ProtocolError> {
    let status = state.audio.query().status().map_err(audio_error)?;
    if status.recording.active || status.recording.processing {
        return Err(command_error("Stop recording before switching Projects."));
    }
    Ok(())
}

/// Switches the active Project without waiting for its audio graph.
///
/// Playback stops so the previous Project cannot keep sounding, then the new
/// canonical state is published and its graph is projected asynchronously.
/// Progress and failure of that projection travel through
/// `RuntimeProjectionStatus`, and the previous graph stays active until the new
/// one is promoted.
fn activate_project(
    state: &HostState,
    writer: &mut riffra_host::open_project::ProjectWriter<'_>,
    project_id: &str,
) -> Result<(ControlOutput, u64), ProtocolError> {
    state.end_audition_for_project(&state.project.read().canonical.project_id);
    if !state.safe_mode {
        state
            .audio
            .ephemeral()
            .close_editor_before_project_switch(PROJECT_EDITOR_CLOSE_TIMEOUT)
            .map_err(|error| command_error(error.to_string()))?;
    }
    state.take_closing_plugin_changes(writer)?;
    state
        .plugin_observations
        .reset_timeline(state.runtime_generation())
        .map_err(|error| command_error(error.to_string()))?;
    if !state.safe_mode
        && let Err(error) = state.audio.lifecycle().ensure_running_and_reproject(
            "The audio engine is restarting before the Project switch.",
        )
    {
        tracing::warn!(%error, "audio engine could not be prepared for the Project switch");
    }
    let previous_project_id = writer.project().core.canonical_state().project_id;
    state
        .project_store
        .stop_project_cleanup(&previous_project_id)
        .map_err(|error| command_error(error.to_string()))?;
    let prepared = projects::prepare(&state.project_store, project_id).map_err(command_error)?;
    if !state.safe_mode {
        state
            .runtime
            .stop_and_discard_play_intent()
            .map_err(super::control::runtime_error)?;
    }
    let previous_sequence = writer.project().core.snapshot().sequence;
    let next = riffra_host::open_project::OpenProject {
        storage: prepared.storage,
        recovered: prepared.loaded.recovered,
        core: riffra_core::AppCore::open(
            project_id.to_owned(),
            prepared.loaded,
            previous_sequence + 1,
        ),
    };
    let recovered = next.recovered;
    let previous_session = writer.project().core.snapshot().session.clone();
    state
        .project_store
        .write_workspace(project_id)
        .map_err(|error| command_error(error.to_string()))?;
    state.forget_reflected_score();
    writer.replace(next);
    let snapshot = state.project.read();
    let sequence = snapshot.canonical.sequence;
    let score_sync = super::state::initial_score_sync(&snapshot.canonical);
    let activation = ProjectActivationResult {
        project_state: prepared.project_state,
        canonical: crate::client_state::canonical_state(snapshot.canonical.clone()),
        recovered,
    };
    state.finalize_commit(
        riffra_host::open_project::Committed {
            snapshot,
            value: (),
            previous_session,
        },
        super::control::PublishOptions::RUNTIME,
    );
    state
        .events
        .emit(crate::HostEvent::ProjectActivated(activation.clone()));
    state.set_score_sync(score_sync);
    state.notify_score_watch();
    Ok((ControlOutput::ProjectActivation(activation), sequence))
}

fn project_projection_key(
    sequence: u64,
    session: &riffra_core::CreativeSession,
) -> riffra_core::ProjectionKey {
    riffra_core::ProjectionKey {
        sequence: sequence.saturating_add(1),
        session_revision: session.arrangement.revision,
    }
}

fn apply_project_runtime_candidate(
    state: &HostState,
    project_id: &str,
    session: &riffra_core::CreativeSession,
    work: &riffra_core::WorkState,
    key: riffra_core::ProjectionKey,
) -> Result<(), ProtocolError> {
    state
        .runtime
        .apply_candidate_and_wait(
            Arc::new(
                state
                    .project_proposed_session(project_id, session, work)
                    .map_err(command_error)?,
            ),
            key,
        )
        .map(|_| ())
        .map_err(project_runtime_projection_error)
}

fn rebuild_failure(
    state: &HostState,
    previous: &CanonicalState,
    failure: ProtocolError,
) -> ProtocolError {
    // A concurrent canonical change already submitted a projection that owns
    // the runtime; restoring the snapshot prepared against would overwrite it.
    if !canonical_still_is(state, previous) {
        return failure;
    }
    let cause = serde_json::to_value(&failure).unwrap_or(Value::Null);
    match apply_project_runtime_transition(state, previous, &previous.project_id) {
        Ok(()) => ProtocolError::new(
            ErrorCode::CommandFailed,
            format!("Score rebuild failed: {}", failure.message),
        )
        .with_details(serde_json::json!({
            "domain": "score",
            "kind": "scoreRebuildFailed",
            "projectId": previous.project_id,
            "cause": cause,
        })),
        Err(restore_error) => super::audio::graph_failed(format!(
            "Score rebuild failed: {}; previous audio could not be restored: {}",
            failure.message, restore_error.message
        ))
        .with_details(serde_json::json!({
            "domain": "score",
            "kind": "scoreRebuildFailed",
            "projectId": previous.project_id,
            "cause": cause,
            "restoreError": serde_json::to_value(restore_error).unwrap_or(Value::Null),
        })),
    }
}

fn canonical_still_is(state: &HostState, expected: &CanonicalState) -> bool {
    let current = state.project.read();
    current.canonical.project_id == expected.project_id
        && current.canonical.sequence == expected.sequence
}

fn score_source_changed(path: Option<&str>) -> ProtocolError {
    ProtocolError::new(
        ErrorCode::Conflict,
        "the linked Score file changed before it could be applied",
    )
    .with_details(serde_json::json!({
        "domain": "score",
        "kind": "scoreSourceChanged",
        "path": path,
    }))
}

fn restore_source_changed(
    state: &HostState,
    previous: &CanonicalState,
    path: Option<&str>,
) -> ProtocolError {
    if !canonical_still_is(state, previous) {
        return score_source_changed(path);
    }
    match apply_project_runtime_transition(state, previous, &previous.project_id) {
        Ok(()) => score_source_changed(path),
        Err(restore_error) => super::audio::graph_failed(format!(
            "the linked Score file changed before it could be applied; previous audio could not be restored: {}",
            restore_error.message
        ))
        .with_details(serde_json::json!({
            "domain": "score",
            "kind": "scoreSourceChanged",
            "projectId": previous.project_id,
            "path": path,
            "restoreError": serde_json::to_value(restore_error).unwrap_or(Value::Null),
        })),
    }
}

/// Canonical write access for a Score rebuild.
///
/// Commands prepare against a published snapshot and defer the writer until
/// the commit; the Score watcher already holds the writer while it rebuilds
/// from a file it judged under that lock.
enum ScoreWrite<'w, 'a> {
    Held(&'w mut riffra_host::open_project::ProjectWriter<'a>),
    Staged(Box<super::control::StagedWriteContext<'a>>),
}

impl<'a> ScoreWrite<'_, 'a> {
    fn commit<T>(
        &mut self,
        edit: impl FnOnce(&mut riffra_host::open_project::ProjectWriter<'a>) -> Result<T, ProtocolError>,
    ) -> Result<T, ProtocolError> {
        let writer = self.reacquire_writer()?;
        edit(writer)
    }

    fn reacquire_writer(
        &mut self,
    ) -> Result<&mut riffra_host::open_project::ProjectWriter<'a>, ProtocolError> {
        match self {
            Self::Held(writer) => Ok(writer),
            Self::Staged(staged) => staged.reacquire_writer(),
        }
    }
}

/// The song one render or visual export plays.
pub(super) struct RenderSong {
    pub(super) canonical: CanonicalState,
    /// What the song leaves out of its linked Score.
    pub(super) warnings: Vec<String>,
}

/// Reflects the linked Score file and returns the song to render or export.
///
/// Any rebuild of the Score watcher finishes first. The files are compared
/// again after each rebuild, so the returned song holds what they had when no
/// newer save was found.
///
/// # Errors
/// Fails when the Project was switched, or when the Score could not be
/// reflected and `allow_stale` does not accept the song without it.
pub(super) fn ensure_score_reflected(
    state: &HostState,
    project_id: &str,
    allow_stale: bool,
) -> Result<RenderSong, ProtocolError> {
    let _rebuild = state
        .score_rebuild
        .lock()
        .expect("Score rebuild lock was poisoned");
    let mut attempts = 0;
    loop {
        let snapshot = state.project.read();
        let current = &snapshot.canonical;
        if current.project_id != project_id {
            return Err(ProtocolError::project_conflict(
                project_id,
                &current.project_id,
            ));
        }
        let path = score_path(&current.session).unwrap_or_default();
        let song = |warnings| RenderSong {
            canonical: current.clone(),
            warnings,
        };
        let error = match state.judge_score(&snapshot) {
            Verdict::Unlinked | Verdict::Synced | Verdict::Unreflected => {
                return Ok(song(Vec::new()));
            }
            Verdict::Held => {
                return Ok(song(vec![format!(
                    "changes to the Score file are not included because the Project also has changes the file does not have: {path}"
                )]));
            }
            Verdict::Failed => command_error(unreadable_score(path)),
            Verdict::Changed if attempts == SCORE_REBUILD_ATTEMPTS => {
                score_source_changed(Some(path))
            }
            Verdict::Changed => {
                attempts += 1;
                let source = CommitSource::new(Origin::ScoreFile, "score.rebuild");
                let mut write = staged_score_write(state, source, current);
                match rebuild_score_for(state, &mut write, current, &linked_file(), false, None) {
                    Ok(_) => continue,
                    Err(error) if overtaken(state, current, &error) => continue,
                    Err(error) => error,
                }
            }
        };
        if allow_stale {
            return Ok(song(vec![format!(
                "changes to the Score file are not included because they could not be reflected: {}",
                error.message
            )]));
        }
        return Err(ProtocolError::new(
            ErrorCode::CommandFailed,
            format!("the linked Score file is not reflected: {}", error.message),
        )
        .with_details(serde_json::json!({
            "domain": "score",
            "reason": "scoreNotReflected",
            "path": path,
            "diagnostics": failure_diagnostics(&error),
        })));
    }
}

/// Whether another commit or a newly saved file invalidated a rebuild.
fn overtaken(state: &HostState, prepared: &CanonicalState, error: &ProtocolError) -> bool {
    error.code == ErrorCode::Conflict || !canonical_still_is(state, prepared)
}

/// Parameters that rebuild from the linked file as it is linked.
fn linked_file() -> riffra_api::params::ProjectRebuildScoreParams {
    riffra_api::params::ProjectRebuildScoreParams {
        path: None,
        bindings: BTreeMap::new(),
    }
}

/// Rebuilds the active Project after any rebuild of the Score watcher finished.
///
/// A rebuild is prepared against a published snapshot, so another commit or a
/// newly saved file can overtake it. It then starts over from the new state,
/// which reports an unchanged Project when that state already has the Score.
fn rebuild_active_score(
    state: &HostState,
    project_id: &str,
    params: &riffra_api::params::ProjectRebuildScoreParams,
    source: &CommitSource,
) -> Result<ScoreRebuild, ProtocolError> {
    let _rebuild = state
        .score_rebuild
        .lock()
        .expect("Score rebuild lock was poisoned");
    let mut attempt = 1;
    loop {
        let snapshot = state.project.read();
        let current = &snapshot.canonical;
        if current.project_id != project_id {
            return Err(ProtocolError::project_conflict(
                project_id,
                &current.project_id,
            ));
        }
        let mut write = staged_score_write(state, source.clone(), current);
        let error = match rebuild_score_for(state, &mut write, current, params, false, None) {
            Ok(rebuild) => return Ok(rebuild),
            Err(error) => error,
        };
        if !overtaken(state, current, &error) || attempt == SCORE_REBUILD_ATTEMPTS {
            return Err(error);
        }
        tracing::debug!(%error.message, attempt, "Score rebuild was overtaken and starts over");
        attempt += 1;
    }
}

fn staged_score_write<'a>(
    state: &'a HostState,
    source: CommitSource,
    current: &CanonicalState,
) -> ScoreWrite<'a, 'a> {
    ScoreWrite::Staged(Box::new(super::control::StagedWriteContext::new(
        state,
        current.clone(),
        source,
    )))
}

fn rebuild_score_for(
    state: &HostState,
    write: &mut ScoreWrite<'_, '_>,
    current: &CanonicalState,
    params: &riffra_api::params::ProjectRebuildScoreParams,
    link: bool,
    linked: Option<&CreativeSession>,
) -> Result<ScoreRebuild, ProtocolError> {
    let previous = linked.unwrap_or(&current.session);
    let rebuilt = prepare_score(state, previous, params, link).map_err(|failure| *failure.error)?;
    accept_score(state, write, current, rebuilt, link)
}

/// A Score that could not be reflected and the files read until it failed.
pub(super) struct ScoreFailure {
    pub(super) error: Box<ProtocolError>,
    pub(super) inputs: ScoreInputs,
}

impl From<ProtocolError> for ScoreFailure {
    fn from(error: ProtocolError) -> Self {
        Self {
            error: error.into(),
            inputs: ScoreInputs::default(),
        }
    }
}

/// Builds the candidate a Score file describes without changing the Project.
fn prepare_score(
    state: &HostState,
    previous: &CreativeSession,
    params: &riffra_api::params::ProjectRebuildScoreParams,
    link: bool,
) -> Result<ScoreOutcome, ScoreFailure> {
    ensure_recording_idle(state)?;
    let refused = |error: riffra_score::score_yaml::import::ImportError| {
        command_error(error.message).with_details(error.details)
    };
    if link {
        riffra_score::score_yaml::import::link(
            previous,
            params.path.as_deref().expect("linking names a Score file"),
            &state.library_db,
            &state.built_in_instruments,
            &state.binaries.engine,
            &state.binaries.sonalloy,
        )
        .map_err(|error| refused(error).into())
    } else {
        riffra_score::score_yaml::import::rebuild(
            previous,
            params.path.as_deref(),
            &params.bindings,
            &state.library_db,
            &state.built_in_instruments,
            &state.binaries.engine,
            &state.binaries.sonalloy,
        )
        .map_err(|failure| ScoreFailure {
            error: refused(failure.error).into(),
            inputs: failure.inputs,
        })
    }
}

/// Commits a prepared Score candidate and publishes the synchronized state.
fn accept_score(
    state: &HostState,
    write: &mut ScoreWrite<'_, '_>,
    current: &CanonicalState,
    mut rebuilt: ScoreOutcome,
    link: bool,
) -> Result<ScoreRebuild, ProtocolError> {
    let path = score_path(&rebuilt.session).map(str::to_owned);
    if rebuilt.source_changed() {
        return Err(score_source_changed(path.as_deref()));
    }
    let inputs = rebuilt.inputs().clone();
    let keep_inputs = || {
        if let Some(path) = &path {
            state.set_reflected_score(&current.project_id, path, inputs.clone());
        }
    };
    let changed = rebuilt.changed;
    let yaml_changed = rebuilt.yaml_changed;
    let link_changed = rebuilt.link_changed;
    let diagnostics = rebuilt.diagnostics.clone();
    let result = |sequence: u64, residual: Option<HistoryDiff>| ScoreRebuild {
        project_id: current.project_id.clone(),
        changed,
        yaml_changed,
        link_changed,
        sequence,
        path: path.clone(),
        diagnostics: diagnostics.clone(),
        residual,
    };
    let committed = match rebuilt.candidate(&current.session) {
        None if current.history.score_base.as_ref() == Some(&current.history.head) => {
            keep_inputs();
            state.set_score_sync(super::state::score_sync_of(current, diagnostics.clone()));
            state.notify_score_watch();
            return Ok(result(current.sequence, None));
        }
        None => write.commit(|writer| {
            writer
                .commit(|mut app| app.adopt_head_as_score_base())
                .inspect(|_| keep_inputs())
                .map_err(|error| command_error(error.to_string()))
        })?,
        Some(candidate) => {
            let key = project_projection_key(current.sequence, &candidate);
            state.discard_pending_plugin_observations()?;
            state
                .plugin_observations
                .reset_timeline(state.runtime_generation())
                .map_err(|error| command_error(error.to_string()))?;
            if !state.safe_mode {
                let mut work = current.work.clone();
                work.rescale_nearest(candidate.arrangement.timebase.ppq);
                if let Err(error) = apply_project_runtime_candidate(
                    state,
                    &current.project_id,
                    &candidate,
                    &work,
                    key,
                ) {
                    return Err(rebuild_failure(state, current, error));
                }
                if rebuilt.source_changed() {
                    return Err(restore_source_changed(state, current, path.as_deref()));
                }
            }
            let action = if link { "score.link" } else { "score.rebuild" };
            match write.commit(|writer| {
                if !state.safe_mode
                    && let Err(error) = state.runtime.commit_candidate_as_canonical(key)
                {
                    return Err(super::audio::graph_failed(format!(
                        "Score rebuild candidate could not be promoted: {error}"
                    )));
                }
                writer
                    .commit(|mut app| app.commit_score(candidate, action))
                    .inspect(|_| keep_inputs())
                    .map_err(|error| command_error(error.to_string()))
            }) {
                Ok(committed) => committed,
                Err(error) if state.safe_mode => return Err(error),
                Err(error) => return Err(rebuild_failure(state, current, error)),
            }
        }
    };
    if changed {
        rebuilt.retain();
    }
    let canonical = committed.snapshot.canonical.clone();
    let (mutation, ()) = state.finalize_commit(committed, super::control::PublishOptions::RUNTIME);
    let sequence = mutation.canonical.sequence;
    let residual = riffra_score::score_yaml::locate::residual_history_diff(current, &canonical)
        .map_err(|error| command_error(error.to_string()))?;
    if changed && let Ok(project_state) = project_state(state) {
        state
            .events
            .emit(crate::HostEvent::ProjectStateChanged(project_state));
    }
    state.set_score_sync(super::state::score_sync_of(&canonical, diagnostics.clone()));
    state.notify_score_watch();
    Ok(result(sequence, residual))
}

/// Rebuilds the active Project from its linked Score file.
///
/// # Errors
/// Returns the failure with the files read until then, whose change makes
/// another attempt worthwhile.
pub(super) fn synchronize_score(
    state: &HostState,
    writer: &mut riffra_host::open_project::ProjectWriter<'_>,
) -> Result<(), ScoreFailure> {
    let current = writer.project().core.canonical_state();
    let rebuilt = prepare_score(state, &current.session, &linked_file(), false)?;
    let inputs = rebuilt.inputs().clone();
    accept_score(
        state,
        &mut ScoreWrite::Held(writer),
        &current,
        rebuilt,
        false,
    )
    .map(drop)
    .map_err(|error| ScoreFailure {
        error: error.into(),
        inputs,
    })
}

fn ensure_recording_idle(state: &HostState) -> Result<(), ProtocolError> {
    let status = state.audio.query().status().map_err(audio_error)?;
    if status.recording.active || status.recording.processing {
        return Err(command_error(
            "Stop recording before synchronizing the linked Score.",
        ));
    }
    Ok(())
}

pub(super) fn apply_project_runtime_transition(
    state: &HostState,
    canonical: &CanonicalState,
    project_id: &str,
) -> Result<(), ProtocolError> {
    if state.safe_mode {
        return Ok(());
    }

    let key = riffra_core::ProjectionKey {
        sequence: canonical.sequence,
        session_revision: canonical.session.arrangement.revision,
    };
    state.runtime.restore_canonical(key);
    state
        .runtime
        .apply_and_wait(
            Arc::new(
                state
                    .project_live_session(project_id, &canonical.session, &canonical.work)
                    .map_err(command_error)?,
            ),
            key,
        )
        .map_err(project_runtime_projection_error)?;
    Ok(())
}

fn project_runtime_projection_error(error: riffra_engine::RuntimeError) -> ProtocolError {
    let cause = super::control::runtime_error(error);
    let message = format!("Project runtime projection failed: {}", cause.message);
    super::audio::graph_failed(message.clone()).with_details(serde_json::json!({
        "domain": "audioRuntime",
        "kind": "graphFailed",
        "message": message,
        "cause": serde_json::to_value(cause).unwrap_or(Value::Null),
    }))
}

/// Returns the path of the Score file the Project is linked to.
fn score_path(session: &CreativeSession) -> Option<&str> {
    session.score_source.as_ref()?.path.as_deref()
}

fn export_error(error: riffra_score::score_yaml::export::ExportError) -> ProtocolError {
    command_error(error.message).with_details(error.details)
}

/// Maps a refused or failed Score file write to a command result.
fn song_file_error(error: riffra_score::score_yaml::song_folder::SongFileError) -> ProtocolError {
    let code = if error.is_refusal() {
        ErrorCode::InvalidRequest
    } else {
        ErrorCode::CommandFailed
    };
    let kind = error.kind();
    let error = ProtocolError::new(code, error.to_string());
    match kind {
        Some(kind) => error.with_details(serde_json::json!({"domain": "score", "kind": kind})),
        None => error,
    }
}

fn omissions_error(omissions: &[riffra_api::output::ScoreExportOmission]) -> ProtocolError {
    let subjects = omissions
        .iter()
        .map(|omission| omission.subject.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    command_error(format!("the Score cannot express this Project: {subjects}")).with_details(
        serde_json::json!({
            "domain": "score",
            "kind": "scoreExportOmissions",
            "omissions": omissions,
        }),
    )
}

fn command_error(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::CommandFailed, message)
}

#[cfg(test)]
mod tests {
    use crate::{DawHost, HostConfig, NoopHostEventSink, RuntimeBinaries};
    use riffra_control::{ControlRequest, ErrorCode, RequestOrigin};
    use riffra_core::new_instance_id;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::Arc;

    #[test]
    fn reopening_current_project_loads_the_final_state_saved_before_preparation() {
        let root = std::env::temp_dir().join(format!("riffra-reopen-{}", new_instance_id()));
        let mut session = riffra_core::CreativeSession::new(1);
        let mut track = riffra_core::Track::audio("track:1".try_into().unwrap(), "Track".into());
        track.effects.push(
            riffra_core::EffectDevice::new(
                "device:1".try_into().unwrap(),
                "Effect".into(),
                "effect.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        let state = super::HostState::for_test(
            &root,
            session,
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        let worker = super::super::persistence::PluginStatePersistenceCoordinator::start(
            Arc::downgrade(&state),
            state.event_hub.subscribe_plugin_persistence(),
        );
        *state.plugin_persistence_commands.lock().unwrap() = Some(worker.commands.clone());
        let mut writer = state.project.write(crate::test_support::commit_source());
        let project_id = writer.project().core.project_id().to_owned();
        state.events.emit(crate::HostEvent::PluginStateObserved(
            riffra_engine::PluginStateObserved {
                target: riffra_engine::PluginObservationTarget::Timeline {
                    project_id: project_id.clone(),
                    owner: riffra_core::EffectOwner::Track {
                        id: "track:1".try_into().unwrap(),
                    },
                    device_id: riffra_core::DeviceId::new("device:1").unwrap(),
                },
                projection_revision: 0,
                edit_token: 1,
                state: riffra_engine::RuntimePluginState {
                    parameter_values: vec![0.5],
                    state_data: Some("c3RhdGU=".into()),
                    program_index: None,
                },
                is_final: true,
                source_plugin_path: Some("effect.vst3".into()),
            },
        ));

        super::activate_project(&state, &mut writer, &project_id).unwrap();
        let canonical = writer.project().core.canonical_state();
        let plugin = canonical.session.arrangement.tracks[0].effects[0]
            .as_vst3()
            .unwrap();
        assert_eq!(plugin.state_data.as_deref(), Some("c3RhdGU="));
        assert_eq!(plugin.parameter_values, [0.5]);
        drop(writer);
        worker.shutdown(true);
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    fn open_safe_host(label: &str) -> (DawHost, PathBuf) {
        let data_root = std::env::temp_dir().join(format!(
            "riffra-host-project-{label}-{}-{}",
            std::process::id(),
            new_instance_id()
        ));
        let host = DawHost::open(
            HostConfig {
                data_root: data_root.clone(),
                showcase_resources_root: data_root.clone(),
                built_in_instruments_root: crate::test_support::prepare_built_in_resource_root(
                    &data_root,
                ),
                safe_mode: true,
                binaries: RuntimeBinaries::new(
                    data_root.join("riffra-engine"),
                    data_root.join("sonalloy"),
                ),
            },
            Arc::new(NoopHostEventSink),
        )
        .unwrap();
        (host, data_root)
    }

    #[test]
    fn score_commands_diagnose_without_creating_projects_and_reject_unlinked_rebuilds() {
        let (host, data_root) = open_safe_host("score-commands");
        let project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let score = data_root.join("broken.score.yaml");
        std::fs::write(
            &score,
            "meta: {title: Broken, bpm: 120, meter: 4/4, tuning: 12edo}
form: [{section: verse, bars: 1, tonic: C}]
sections: {verse: {parts: {main: {instrument: lead, phrase: theme}}}}
phrases: {theme: [\"1 - - - | 3 - - - | 5 - - - | 1' - - -\"]}
instruments: {lead: {preset: LEAD/001-analog-saw-lead, voices: 8}}
",
        )
        .unwrap();
        let request = |command: &str, params| {
            host.dispatch_control(
                ControlRequest::new("score-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id.clone()),
            )
        };

        let validation = request("score.validate", json!({"path": score, "bindings": {}}));
        assert!(validation.ok, "{:?}", validation.error);
        let result: riffra_api::output::ScoreValidation =
            serde_json::from_value(validation.result.unwrap().value).unwrap();
        assert!(!result.valid);
        assert_eq!(result.diagnostics[0].path, "instruments.lead.voices");
        assert!(result.diagnostics[0].line > 0);
        assert!(result.diagnostics[0].column > 0);
        assert!(result.summary.is_none());

        let inspection = request("score.inspect", json!({"path": score, "bindings": {}}));
        assert!(!inspection.ok);
        assert_eq!(
            inspection.error.as_ref().map(|error| error.code),
            Some(ErrorCode::InvalidRequest)
        );

        let rebuild = request("project.rebuild-score", json!({}));
        assert!(!rebuild.ok);
        assert_eq!(
            rebuild.error.as_ref().map(|error| error.code),
            Some(ErrorCode::CommandFailed)
        );
        assert!(
            rebuild
                .error
                .unwrap()
                .message
                .contains("not linked to a Score")
        );

        let canonical = host.canonical_state().unwrap();
        assert_eq!(canonical.project_id, project_id);
        assert_eq!(canonical.sequence, 0);
        assert!(canonical.session.arrangement.tracks.is_empty());
        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    fn linked_score_text(first_degree: &str) -> String {
        format!(
            r#"{{
                "meta":{{"title":"Linked","bpm":120,"meter":"4/4","tuning":"12edo","gate":1}},
                "form":[{{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}}],
                "instruments":{{"bass":{{"source":{{"vst3":{{"plugin":"Bass"}}}}}}}},
                "sections":{{"verse":{{"parts":{{"main":{{"instrument":"bass","phrase":"theme"}}}}}}}},
                "phrases":{{"theme":["{first_degree} - - - | 3 - - - | 5 - - - | 1' - - -"]}}
            }}"#
        )
    }

    fn register_bass_plugin(data_root: &std::path::Path) {
        use riffra_api::output::{
            PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport,
        };

        let plugin_path = data_root.join("Bass.vst3");
        std::fs::create_dir_all(&plugin_path).unwrap();
        riffra_catalog::plugins::catalog::save(
            data_root,
            &ScanReport {
                root: data_root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins: vec![PluginEntry {
                    id: "bass".into(),
                    name: "Bass".into(),
                    vendor: None,
                    version: None,
                    identifier: Some("bass-class".into()),
                    format: PluginFormat::Vst3,
                    role: Some(PluginRole::Instrument),
                    path: plugin_path.to_string_lossy().into_owned(),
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
    }

    fn wait_for_score_state(
        host: &DawHost,
        expected: riffra_api::output::ScoreSyncState,
        sequence: Option<u64>,
    ) -> u64 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let bootstrap = host.bootstrap().unwrap();
            if bootstrap.score_sync.state == expected
                && sequence.is_none_or(|sequence| bootstrap.canonical.sequence == sequence)
            {
                return bootstrap.canonical.sequence;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "unexpected score status: {:?}",
                bootstrap.score_sync
            );
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    #[test]
    fn an_explicit_rebuild_succeeds_while_the_watcher_reflects_the_same_save() {
        use riffra_api::output::ScoreSyncState;

        // Arrange
        let (host, data_root) = open_safe_host("score-rebuild-race");
        register_bass_plugin(&data_root);
        let score = data_root.join("linked.score.yaml");
        std::fs::write(&score, linked_score_text("1")).unwrap();
        let project_id = || host.bootstrap().unwrap().project_state.active_project_id;
        let request = |command: &str, params| {
            host.dispatch_control(
                ControlRequest::new("score-race-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id()),
            )
        };
        assert!(request("project.import-score", json!({"path": score})).ok);
        wait_for_score_state(&host, ScoreSyncState::Synced, None);

        // Act and assert: rebuilds started around the moment the watcher settles
        for step in 0..12_u64 {
            let degree = if step % 2 == 0 { "2" } else { "1" };
            std::fs::write(&score, linked_score_text(degree)).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(80 + step * 6));
            let response = request("project.rebuild-score", json!({}));
            assert!(response.ok, "step {step}: {:?}", response.error);
            let canonical = host.canonical_state().unwrap();
            assert_eq!(
                canonical.session.score_source.unwrap().yaml,
                linked_score_text(degree).into()
            );
        }

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn the_watcher_holds_changes_the_file_does_not_have_until_the_score_is_rebuilt() {
        use riffra_api::output::ScoreSyncState;

        // Arrange
        let (host, data_root) = open_safe_host("score-unreflected");
        register_bass_plugin(&data_root);
        let score = data_root.join("linked.score.yaml");
        std::fs::write(&score, linked_score_text("1")).unwrap();
        let request = |command: &str, params| {
            let project_id = host.bootstrap().unwrap().project_state.active_project_id;
            let response = host.dispatch_control(
                ControlRequest::new("score-watch-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id),
            );
            assert!(response.ok, "{command}: {:?}", response.error);
        };
        let wait_for = |expected: ScoreSyncState, sequence: Option<u64>| {
            wait_for_score_state(&host, expected, sequence)
        };
        let settle = || std::thread::sleep(std::time::Duration::from_millis(1500));
        request("project.import-score", json!({"path": score}));
        let imported = wait_for(ScoreSyncState::Synced, None);
        std::fs::write(&score, linked_score_text("2")).unwrap();
        settle();
        let rebuilt = wait_for(ScoreSyncState::Synced, None);
        assert!(rebuilt > imported);

        // Act and assert: undoing the Score revision is not rebuilt from the file
        request("history.undo", json!({}));
        let unreflected = wait_for(ScoreSyncState::Unreflected, None);
        settle();
        assert_eq!(wait_for(ScoreSyncState::Unreflected, None), unreflected);

        // Act and assert: a changed file is held while the Project has unreflected changes
        std::fs::write(&score, linked_score_text("3")).unwrap();
        wait_for(ScoreSyncState::Held, None);
        settle();
        assert_eq!(wait_for(ScoreSyncState::Held, None), unreflected);

        // Act and assert: rebuilding from the file discards the unreflected changes
        request("project.rebuild-score", json!({}));
        let state = host.canonical_state().unwrap();
        assert!(!state.history.unreflected);
        assert!(state.sequence > unreflected);
        wait_for(ScoreSyncState::Synced, Some(state.sequence));
        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn export_score_links_work_state_but_refuses_omissions() {
        let (host, data_root) = open_safe_host("export-score");
        let project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let request = |command: &str, params| {
            host.dispatch_control(
                ControlRequest::new("export-score-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id.clone()),
            )
        };
        assert!(request("track.add", json!({"name":"Take","kind":"audio"})).ok);
        let track_id = host.canonical_state().unwrap().session.arrangement.tracks[0]
            .id
            .clone();
        assert!(request("track.update", json!({"trackId":track_id,"muted":true})).ok);

        let folder = data_root.join("linked");
        let response = request(
            "project.export-score",
            json!({"path": folder, "link": true}),
        );
        assert!(response.ok, "{:?}", response.error);
        assert!(folder.join("score.yaml").is_file());
        let linked = host.canonical_state().unwrap();
        assert_eq!(linked.session.arrangement.tracks[0].id, track_id);
        assert!(linked.work.track(&track_id).muted);
        assert!(linked.session.score_source.as_ref().unwrap().path.is_some());
        let again = request(
            "project.export-score",
            json!({"path": data_root.join("second"), "link": true}),
        );
        assert!(!again.ok);
        assert!(!data_root.join("second").exists());

        let created = request("project.create", json!({"name":"Second"}));
        assert!(created.ok, "{:?}", created.error);
        let second_id = host.bootstrap().unwrap().project_state.active_project_id;
        let request = |command: &str, params| {
            host.dispatch_control(
                ControlRequest::new("export-score-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(second_id.clone()),
            )
        };
        assert!(request("track.add", json!({"name":"Bed","kind":"audio"})).ok);
        assert!(request("track.add", json!({"name":"Keys","kind":"instrument"})).ok);
        let keys = host.canonical_state().unwrap().session.arrangement.tracks[1]
            .id
            .clone();
        assert!(
            request(
                "clip.midi.create",
                json!({"trackId":keys,"startTick":0,"durationTicks":1920,"name":"Keys"})
            )
            .ok
        );
        let clip = host
            .canonical_state()
            .unwrap()
            .session
            .arrangement
            .midi_clips[0]
            .id
            .clone();
        assert!(request(
            "clip.midi.note.add",
            json!({"clipId":clip,"pitch":60,"startTick":0,"durationTicks":480,"velocity":100,"channel":1})
        )
        .ok);
        let sequence = host.canonical_state().unwrap().sequence;
        let refused = request(
            "project.export-score",
            json!({"path": data_root.join("refused"), "link": true}),
        );
        assert!(!refused.ok);
        let error = refused.error.unwrap();
        assert_eq!(error.code, ErrorCode::CommandFailed);
        assert_eq!(
            error
                .details
                .as_ref()
                .and_then(|details| details.get("kind")),
            Some(&json!("scoreExportOmissions"))
        );
        assert!(!data_root.join("refused").exists());
        assert_eq!(host.canonical_state().unwrap().sequence, sequence);
        assert!(
            host.canonical_state()
                .unwrap()
                .session
                .score_source
                .is_none()
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn export_score_refuses_link_when_an_audio_clip_changes_its_playback_length() {
        use riffra_core::{AudioClip, CreativeSession, TimelineTick, Track};

        let root =
            std::env::temp_dir().join(format!("riffra-host-audio-length-{}", new_instance_id()));
        std::fs::create_dir_all(root.join("media")).unwrap();
        let wav = root.join("media/rain.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        let library_db = riffra_host::LibraryDb::open(&root).unwrap();
        let asset = riffra_host::register(
            &library_db,
            riffra_core::AssetKind::Audio,
            "Rain",
            wav.to_str().unwrap(),
            None,
        )
        .unwrap();
        // The link path must decide from the omission without copying the source.
        std::fs::remove_file(&wav).unwrap();
        let mut session = CreativeSession::new(1);
        session.arrangement.tracks.push(Track::audio(
            "track:audio".try_into().unwrap(),
            "Audio".into(),
        ));
        let mut clip = AudioClip::full_source(
            "clip:rain".try_into().unwrap(),
            "Rain".into(),
            "track:audio".try_into().unwrap(),
            asset,
            TimelineTick(0),
            48_000,
            48_000,
        );
        clip.timeline_duration.frames = 96_000;
        session.arrangement.audio_clips.push(clip);

        let state = super::HostState::for_test(
            &root,
            session,
            riffra_engine::AudioSupervisor::offline("test"),
            true,
        );
        let before = state.canonical().unwrap();
        let project_id = before.project_id.clone();
        let revision = before.session.arrangement.revision;
        let folder = root.join("song");
        let response = Arc::clone(&state).dispatch_request(
            ControlRequest::new(
                "audio-length-test",
                RequestOrigin::Agent,
                "project.export-score",
                json!({"path": folder, "link": true}),
            )
            .with_expected_project_id(project_id.clone()),
        );
        assert!(!response.ok, "{:?}", response.error);
        let error = response.error.unwrap();
        assert_eq!(error.code, ErrorCode::CommandFailed);
        assert_eq!(
            error
                .details
                .as_ref()
                .and_then(|details| details.get("kind")),
            Some(&json!("scoreExportOmissions"))
        );
        assert!(!folder.exists());
        let after = state.canonical().unwrap();
        assert_eq!(after.sequence, 0);
        assert_eq!(after.session.arrangement.revision, revision);
        assert!(after.session.score_source.is_none());
        drop(state);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn attached_host_exports_midi_from_canonical_state() {
        let (host, data_root) = open_safe_host("midi-export");
        let project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let request = |command: &str, params| {
            host.dispatch_control(
                ControlRequest::new("midi-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id.clone()),
            )
        };
        assert!(request("track.add", json!({"name":"Voice","kind":"instrument"})).ok);
        let track_id = host.canonical_state().unwrap().session.arrangement.tracks[0]
            .id
            .clone();
        assert!(
            request(
                "clip.midi.create",
                json!({"trackId":track_id,"startTick":960,"durationTicks":1920,"name":"Voice"})
            )
            .ok
        );
        let clip_id = host
            .canonical_state()
            .unwrap()
            .session
            .arrangement
            .midi_clips[0]
            .id
            .clone();
        assert!(request("clip.midi.note.add", json!({"clipId":clip_id,"pitch":60,"startTick":120,"durationTicks":240,"velocity":100,"channel":1,"lyric":"み"})).ok);
        let path = data_root.join("voice.mid");
        let response = request("music.export-midi", json!({"clipId":clip_id,"output":path}));
        assert!(response.ok, "{:?}", response.error);
        let (_, notes, _) = riffra_host::parse_smf(&std::fs::read(path).unwrap(), None).unwrap();
        assert_eq!(notes[0].lyric.as_deref(), Some("み"));
        assert_eq!(notes[0].start_tick.0, 120);
        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn project_creation_activates_the_new_session_and_persists_the_workspace() {
        let (host, data_root) = open_safe_host("create");
        let initial_project_id = host.bootstrap().unwrap().project_state.active_project_id;

        let response = host.dispatch_control(
            ControlRequest::new(
                "project-create",
                RequestOrigin::Agent,
                "project.create",
                json!({"name": "Second"}),
            )
            .with_expected_project_id(initial_project_id.clone()),
        );

        assert!(response.ok);
        let activation: riffra_api::output::ProjectActivationResult =
            serde_json::from_value(response.result.unwrap().value).unwrap();
        let active_project_id = activation.project_state.active_project_id.clone();
        assert_ne!(active_project_id, initial_project_id);
        assert_eq!(
            host.canonical_state().unwrap().session.project_name,
            Some("Second".into())
        );
        assert!(data_root.join("workspace.json").is_file());
        assert!(
            data_root
                .join("projects")
                .join(active_project_id)
                .join("history.json")
                .is_file()
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn project_deletion_removes_an_inactive_project_and_refuses_the_active_one() {
        // Arrange
        let (host, data_root) = open_safe_host("delete");
        let initial_project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let created = host.dispatch_control(
            ControlRequest::new(
                "project-create",
                RequestOrigin::Agent,
                "project.create",
                json!({"name": "Second"}),
            )
            .with_expected_project_id(initial_project_id.clone()),
        );
        let activation: riffra_api::output::ProjectActivationResult =
            serde_json::from_value(created.result.unwrap().value).unwrap();
        let active_project_id = activation.project_state.active_project_id;
        let delete = |id: &str, project_id: &str| {
            host.dispatch_control(
                ControlRequest::new(
                    id,
                    RequestOrigin::Agent,
                    "project.delete",
                    json!({ "projectId": project_id }),
                )
                .with_expected_project_id(active_project_id.clone()),
            )
        };

        // Act
        let refused = delete("delete-active", &active_project_id);
        let deleted = delete("delete-first", &initial_project_id);

        // Assert
        assert!(!refused.ok);
        assert!(deleted.ok);
        let listed: riffra_api::output::ProjectState =
            serde_json::from_value(deleted.result.unwrap().value).unwrap();
        assert_eq!(listed.projects.len(), 1);
        assert_eq!(listed.projects[0].project_id, active_project_id);
        assert!(!data_root.join("projects").join(initial_project_id).exists());

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn long_edit_history_keeps_background_cleanup_and_library_consistent() {
        // Arrange
        let (host, data_root) = open_safe_host("long-history");
        let host = Arc::new(host);
        let project_id = host.bootstrap().unwrap().project_state.active_project_id;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let search_host = Arc::clone(&host);
        let search_stop = Arc::clone(&stop);
        let search_project_id = project_id.clone();
        let search = std::thread::spawn(move || {
            let mut searches = 0_usize;
            while !search_stop.load(std::sync::atomic::Ordering::Acquire) {
                let response = search_host.dispatch_control(
                    ControlRequest::new(
                        format!("search-{searches}"),
                        RequestOrigin::Agent,
                        "asset.search",
                        json!({"query": "Take"}),
                    )
                    .with_expected_project_id(search_project_id.clone()),
                );
                assert!(response.ok, "{:?}", response.error);
                searches += 1;
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            searches
        });

        // Act: exceed the history limit while a reader and cleanup run.
        for index in 0..205 {
            let response = host.dispatch_control(
                ControlRequest::new(
                    format!("edit-{index}"),
                    RequestOrigin::Agent,
                    "session.settings.update",
                    json!({"projectName": format!("Take {index}")}),
                )
                .with_expected_project_id(project_id.clone()),
            );
            assert!(response.ok, "edit {index}: {:?}", response.error);
        }
        let work_only = host.dispatch_control(
            ControlRequest::new(
                "work-note",
                RequestOrigin::Agent,
                "session.settings.update",
                json!({"note": "final note"}),
            )
            .with_expected_project_id(project_id.clone()),
        );
        assert!(work_only.ok, "{:?}", work_only.error);
        for index in 0..5 {
            let undo = host.dispatch_control(
                ControlRequest::new(
                    format!("undo-{index}"),
                    RequestOrigin::Agent,
                    "history.undo",
                    json!({}),
                )
                .with_expected_project_id(project_id.clone()),
            );
            assert!(undo.ok, "{:?}", undo.error);
            let redo = host.dispatch_control(
                ControlRequest::new(
                    format!("redo-{index}"),
                    RequestOrigin::Agent,
                    "history.redo",
                    json!({}),
                )
                .with_expected_project_id(project_id.clone()),
            );
            assert!(redo.ok, "{:?}", redo.error);
        }
        let created = host.dispatch_control(
            ControlRequest::new(
                "create-other",
                RequestOrigin::Agent,
                "project.create",
                json!({"name": "Other"}),
            )
            .with_expected_project_id(project_id.clone()),
        );
        assert!(created.ok, "{:?}", created.error);
        let activation: riffra_api::output::ProjectActivationResult =
            serde_json::from_value(created.result.unwrap().value).unwrap();
        let active_project_id = activation.project_state.active_project_id;

        // Assert: work state was not rolled back, and deletion completes after
        // stopping the Project's cleanup worker.
        let work_path = data_root
            .join("projects")
            .join(&project_id)
            .join("work.json");
        let work = std::fs::read_to_string(&work_path).unwrap();
        assert!(work.contains("final note"), "{work}");
        let deleted = host.dispatch_control(
            ControlRequest::new(
                "delete-old",
                RequestOrigin::Agent,
                "project.delete",
                json!({"projectId": project_id}),
            )
            .with_expected_project_id(active_project_id),
        );
        assert!(deleted.ok, "{:?}", deleted.error);
        assert!(!data_root.join("projects").join(&project_id).exists());
        stop.store(true, std::sync::atomic::Ordering::Release);
        let searches = search.join().unwrap();
        assert!(searches > 0);

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn stale_project_bound_mutation_is_rejected_before_dispatch() {
        let (host, data_root) = open_safe_host("stale");
        let initial_project_id = host.bootstrap().unwrap().project_state.active_project_id;

        let created = host.dispatch_control(
            ControlRequest::new(
                "project-create",
                RequestOrigin::Agent,
                "project.create",
                json!({"name": "Second"}),
            )
            .with_expected_project_id(initial_project_id.clone()),
        );
        assert!(created.ok);

        let stale_export_path = data_root.join("stale-project.riffra");
        let stale_export = host.dispatch_control(
            ControlRequest::new(
                "stale-project-export",
                RequestOrigin::Agent,
                "project.export",
                json!({"output": stale_export_path}),
            )
            .with_expected_project_id(initial_project_id.clone()),
        );
        assert!(!stale_export.ok);
        assert_eq!(
            stale_export.error.as_ref().map(|error| error.code),
            Some(ErrorCode::Conflict)
        );
        assert!(!stale_export_path.exists());

        let stale_transport = host.dispatch_control(
            ControlRequest::new(
                "host-owned-transport-play",
                RequestOrigin::Agent,
                "transport.play",
                json!({}),
            )
            .with_expected_project_id(initial_project_id.clone()),
        );
        assert!(!stale_transport.ok);
        assert_eq!(
            stale_transport.error.as_ref().map(|error| error.code),
            Some(ErrorCode::Conflict)
        );

        let response = host.dispatch_control(
            ControlRequest::new(
                "stale-track-add",
                RequestOrigin::Agent,
                "track.add",
                json!({"name": "Rejected", "kind": "instrument"}),
            )
            .with_expected_project_id(initial_project_id.clone()),
        );

        assert!(!response.ok);
        let error = response.error.unwrap();
        assert_eq!(error.code, ErrorCode::Conflict);
        let details = error.details.unwrap();
        assert_eq!(details["expectedProjectId"], initial_project_id);
        assert!(details["currentProjectId"].is_string());
        assert_eq!(
            host.canonical_state()
                .unwrap()
                .session
                .arrangement
                .tracks
                .len(),
            0
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    fn linked_score_with_state(first_degree: &str, state: &str) -> String {
        format!(
            r#"{{
                "meta":{{"title":"Linked","bpm":120,"meter":"4/4","tuning":"12edo","gate":1}},
                "form":[{{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}}],
                "instruments":{{"bass":{{"source":{{"vst3":{{"plugin":"Bass","state":"{state}"}}}}}}}},
                "sections":{{"verse":{{"parts":{{"main":{{"instrument":"bass","phrase":"theme"}}}}}}}},
                "phrases":{{"theme":["{first_degree} - - - | 3 - - - | 5 - - - | 1' - - -"]}}
            }}"#
        )
    }

    fn write_bass_state(data_root: &std::path::Path, state_data: Option<&str>) {
        std::fs::write(
            data_root.join("bass-state.json"),
            serde_json::to_vec(&json!({
                "schemaVersion": 2,
                "pluginIdentifier": "bass-class",
                "pluginPath": data_root.join("Bass.vst3").to_string_lossy(),
                "parameterValues": [0.25, 0.5],
                "stateData": state_data,
            }))
            .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn a_render_plays_the_files_saved_just_before_it_or_reports_why_not() {
        // Arrange
        let (host, data_root) = open_safe_host("render-reflected-score");
        drop(host.score_watch.lock().unwrap().take());
        register_bass_plugin(&data_root);
        write_bass_state(&data_root, None);
        let score = data_root.join("linked.score.yaml");
        std::fs::write(&score, linked_score_with_state("1", "bass-state.json")).unwrap();
        let project_id = || host.bootstrap().unwrap().project_state.active_project_id;
        let request = |command: &str, params| {
            host.dispatch_control(
                ControlRequest::new("render-score-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id()),
            )
        };
        assert!(request("project.import-score", json!({"path": score})).ok);
        let imported = host.canonical_state().unwrap().sequence;
        std::fs::write(data_root.join("bass-state.json"), "broken").unwrap();

        // Act
        let refused = request("render.start", json!({}));
        let rendering = host.state.jobs.rendering();
        let accepted = request("render.start", json!({"allowStaleScore": true}));
        write_bass_state(&data_root, Some("c3RhdGU="));
        let reflected = request("render.start", json!({}));

        // Assert
        let details = refused.error.unwrap().details.unwrap();
        assert_eq!(details["reason"], "scoreNotReflected");
        assert!(
            details["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("bass-state.json")
        );
        assert!(!rendering);
        assert!(accepted.ok, "{:?}", accepted.error);
        assert_eq!(accepted.sequence, Some(imported));
        assert!(reflected.ok, "{:?}", reflected.error);
        assert_eq!(reflected.sequence, Some(imported + 1));

        // Act: the Project and the file both change
        assert!(request("track.add", json!({"name": "Own", "kind": "audio"})).ok);
        std::fs::write(&score, linked_score_with_state("2", "bass-state.json")).unwrap();
        let edited = host.canonical_state().unwrap();
        let held = super::ensure_score_reflected(&host.state, &edited.project_id, false).unwrap();

        // Assert
        assert_eq!(held.canonical, edited);
        assert_eq!(held.warnings.len(), 1);
        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn restore_score_refuses_a_project_or_revision_it_cannot_write_back() {
        // Arrange
        let (host, data_root) = open_safe_host("restore-score-refused");
        drop(host.score_watch.lock().unwrap().take());
        register_bass_plugin(&data_root);
        write_bass_state(&data_root, None);
        let score = data_root.join("linked.score.yaml");
        std::fs::write(&score, linked_score_with_state("1", "bass-state.json")).unwrap();
        let request = |command: &str, params| {
            let project_id = host.bootstrap().unwrap().project_state.active_project_id;
            host.dispatch_control(
                ControlRequest::new("restore-score-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id),
            )
        };
        let refused_kind = |response: &riffra_control::ControlResponse| {
            response
                .error
                .as_ref()
                .and_then(|error| error.details.as_ref())
                .and_then(|details| details.get("kind"))
                .and_then(|kind| kind.as_str())
                .map(str::to_owned)
        };

        // Act and assert: a Project without a linked Score
        let unlinked = request("project.restore-score", json!({}));
        assert_eq!(refused_kind(&unlinked).as_deref(), Some("scoreUnlinked"));

        // Arrange: import the linked Score and rebuild it with a second body
        assert!(request("project.import-score", json!({"path": score})).ok);
        let synced = request("project.restore-score", json!({}));
        assert_eq!(refused_kind(&synced).as_deref(), Some("scoreAlreadySynced"));
        std::fs::write(&score, linked_score_with_state("2", "bass-state.json")).unwrap();
        assert!(request("project.rebuild-score", json!({})).ok);

        // Act and assert: a linked revision restored by a person is not from the Score
        assert!(request("history.restore", json!({"revision": 1})).ok);
        let not_from_score = request("project.restore-score", json!({}));
        assert_eq!(
            refused_kind(&not_from_score).as_deref(),
            Some("headNotFromScore")
        );

        // Arrange: return to the imported revision with the score base still ahead
        assert!(request("history.undo", json!({})).ok);
        assert!(request("history.undo", json!({})).ok);

        // Act and assert: the file changed outside Riffra
        std::fs::write(&score, linked_score_with_state("3", "bass-state.json")).unwrap();
        let changed = request("project.restore-score", json!({}));
        assert_eq!(refused_kind(&changed).as_deref(), Some("scoreFileChanged"));

        // Act and assert: a referenced plugin state changed since the revision
        std::fs::write(&score, linked_score_with_state("2", "bass-state.json")).unwrap();
        write_bass_state(&data_root, Some("c2NvcmU="));
        let dependencies = request("project.restore-score", json!({}));
        assert_eq!(
            refused_kind(&dependencies).as_deref(),
            Some("scoreDependenciesChanged")
        );
        assert_eq!(
            std::fs::read_to_string(&score).unwrap(),
            linked_score_with_state("2", "bass-state.json")
        );
        assert_eq!(host.canonical_state().unwrap().history.head.number, 1);

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn restore_score_writes_the_head_body_back_and_keeps_the_watcher_synced() {
        use riffra_api::output::ScoreSyncState;

        // Arrange
        let (host, data_root) = open_safe_host("restore-score");
        register_bass_plugin(&data_root);
        let score = data_root.join("linked.score.yaml");
        std::fs::write(&score, linked_score_text("1")).unwrap();
        let request = |command: &str, params| {
            let project_id = host.bootstrap().unwrap().project_state.active_project_id;
            let response = host.dispatch_control(
                ControlRequest::new("restore-score-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id),
            );
            assert!(response.ok, "{command}: {:?}", response.error);
            response
        };
        request("project.import-score", json!({"path": score}));
        wait_for_score_state(&host, ScoreSyncState::Synced, None);
        std::fs::write(&score, linked_score_text("2")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        wait_for_score_state(&host, ScoreSyncState::Synced, None);
        request("history.undo", json!({}));
        wait_for_score_state(&host, ScoreSyncState::Unreflected, None);
        assert_eq!(
            std::fs::read_to_string(&score).unwrap(),
            linked_score_text("2")
        );

        // Act
        let response = request("project.restore-score", json!({}));
        let restored: riffra_api::output::ScoreRestore =
            serde_json::from_value(response.result.unwrap().value).unwrap();

        // Assert
        assert_eq!(
            restored.path,
            std::fs::canonicalize(&score)
                .unwrap()
                .to_string_lossy()
                .as_ref()
        );
        assert_eq!(restored.revision, 1);
        assert_eq!(
            std::fs::read_to_string(&score).unwrap(),
            linked_score_text("1")
        );
        let canonical = host.canonical_state().unwrap();
        assert_eq!(canonical.history.head.number, 1);
        assert_eq!(
            canonical.history.score_base.map(|base| base.number),
            Some(1)
        );
        assert!(!canonical.history.unreflected);
        let listed: riffra_api::output::HistoryList =
            serde_json::from_value(request("history.list", json!({})).result.unwrap().value)
                .unwrap();
        assert_eq!(listed.entries.len(), 2);
        assert_eq!(listed.head, 1);
        assert_eq!(listed.score_base.map(|base| base.number), Some(1));
        wait_for_score_state(&host, ScoreSyncState::Synced, Some(canonical.sequence));
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert_eq!(
            wait_for_score_state(&host, ScoreSyncState::Synced, Some(canonical.sequence)),
            canonical.sequence
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn a_written_plugin_state_rebuilds_the_same_state_from_the_score() {
        use riffra_api::output::ScoreFileWritten;

        // Arrange
        let (host, data_root) = open_safe_host("write-plugin-state");
        register_bass_plugin(&data_root);
        write_bass_state(&data_root, Some("c3RhdGU="));
        let score = data_root.join("linked.score.yaml");
        std::fs::write(&score, linked_score_with_state("1", "bass-state.json")).unwrap();
        let request = |command: &str, params| {
            let project_id = host.bootstrap().unwrap().project_state.active_project_id;
            let response = host.dispatch_control(
                ControlRequest::new(
                    "write-plugin-state-test",
                    RequestOrigin::Agent,
                    command,
                    params,
                )
                .with_expected_project_id(project_id),
            );
            assert!(response.ok, "{command}: {:?}", response.error);
            response
        };
        request("project.import-score", json!({"path": score}));
        let imported = host.canonical_state().unwrap();
        let track = imported.session.arrangement.tracks[0].clone();
        let device_id = track.instrument.as_ref().unwrap().id.clone();
        let plugin = track
            .instrument
            .as_ref()
            .unwrap()
            .as_vst3()
            .unwrap()
            .clone();

        // Act
        let response = request(
            "project.score.write-plugin-state",
            json!({
                "owner": {"kind": "track", "trackId": track.id},
                "deviceId": device_id,
                "path": "states/bass.json",
            }),
        );
        let written: ScoreFileWritten =
            serde_json::from_value(response.result.unwrap().value).unwrap();
        let state = host.canonical_state().unwrap();
        std::fs::write(&score, linked_score_with_state("1", &written.path)).unwrap();
        request("project.rebuild-score", json!({}));

        // Assert
        assert_eq!(written.path, "states/bass.json");
        assert!(data_root.join("states/bass.json").is_file());
        assert_eq!(state.history.head.number, imported.history.head.number);
        assert_eq!(state.sequence, imported.sequence);
        let rebuilt = host.canonical_state().unwrap();
        assert_eq!(
            rebuilt.session.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .as_vst3()
                .unwrap(),
            &plugin
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    fn write_take_wav(path: &std::path::Path, frames: u32) {
        let data_length = frames * 2;
        let mut wav = Vec::from(&b"RIFF"[..]);
        wav.extend_from_slice(&(36 + data_length).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&48_000_u32.to_le_bytes());
        wav.extend_from_slice(&96_000_u32.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_length.to_le_bytes());
        wav.resize(44 + data_length as usize, 0);
        std::fs::write(path, wav).unwrap();
    }

    #[test]
    fn write_audio_copies_the_material_and_reports_its_score_place_and_seconds() {
        use riffra_api::output::ScoreAudioWritten;
        use riffra_api::output::ScorePosition;

        // Arrange
        let (host, data_root) = open_safe_host("write-audio");
        write_take_wav(&data_root.join("take.wav"), 24_000);
        let score = data_root.join("linked.score.yaml");
        std::fs::write(
            &score,
            r#"{
                "meta":{"title":"Take","bpm":120,"meter":"4/4","tuning":"12edo","gate":1},
                "form":[{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}],
                "instruments":{"take":{"audio":true}},
                "sections":{"verse":{"audio_clips":[{
                    "id":"take","instrument":"take","file":"take.wav","at":{"bar":1,"step":1},
                    "offset_seconds":0.25,"duration_seconds":0.25,"gain_db":-3,
                    "fade_in_seconds":0.125,"fade_out_seconds":0.25
                }]}}
            }"#,
        )
        .unwrap();
        let request = |command: &str, params| {
            let project_id = host.bootstrap().unwrap().project_state.active_project_id;
            let response = host.dispatch_control(
                ControlRequest::new("write-audio-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id),
            );
            assert!(response.ok, "{command}: {:?}", response.error);
            response
        };
        request("project.import-score", json!({"path": score}));
        let imported = host.canonical_state().unwrap();
        let clip = imported.session.arrangement.audio_clips[0].clone();
        let library_db = riffra_host::LibraryDb::open(&data_root).unwrap();
        let source = riffra_host::resolve_content_location(&library_db, &clip.asset_id)
            .unwrap()
            .unwrap();

        // Act
        let response = request(
            "project.score.write-audio",
            json!({"clipId": clip.id, "path": "audio/take.wav"}),
        );
        let written: ScoreAudioWritten =
            serde_json::from_value(response.result.unwrap().value).unwrap();

        // Assert
        assert_eq!(written.path, "audio/take.wav");
        assert_eq!(
            written.at,
            Some(ScorePosition {
                section: "verse".into(),
                occurrence: 1,
                bar: 1,
                step: "1".into(),
            })
        );
        assert_eq!(written.offset_seconds, 0.25);
        assert_eq!(written.duration_seconds, 0.25);
        assert_eq!(written.gain_db, -3.0);
        assert_eq!(written.fade_in_seconds, 0.125);
        assert_eq!(written.fade_out_seconds, 0.25);
        assert_eq!(
            std::fs::read(data_root.join("audio/take.wav")).unwrap(),
            std::fs::read(source).unwrap()
        );
        assert_eq!(
            host.canonical_state().unwrap().history.head.number,
            imported.history.head.number
        );

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }

    fn shared_score_text(first_degree: &str) -> String {
        format!(
            r#"{{
                "meta":{{"title":"Shared","bpm":120,"meter":"4/4","tuning":"12edo","gate":1}},
                "form":[
                    {{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}},
                    {{"section":"verse","bars":1,"tonic":"C","scale":"ionian"}}
                ],
                "instruments":{{"bass":{{"source":{{"vst3":{{"plugin":"Bass"}}}}}}}},
                "sections":{{"verse":{{"parts":{{"main":{{"instrument":"bass","phrase":"theme"}}}}}}}},
                "phrases":{{"theme":["{first_degree} - - - - - - - 3 - - - - - - -"]}}
            }}"#
        )
    }

    #[test]
    fn a_score_rebuild_reports_the_changes_it_left_behind() {
        use riffra_api::output::ScoreRebuild;
        use riffra_core::ChangeSubject;

        // Arrange
        let (host, data_root) = open_safe_host("rebuild-residual");
        register_bass_plugin(&data_root);
        let score = data_root.join("linked.score.yaml");
        std::fs::write(&score, shared_score_text("1")).unwrap();
        let request = |command: &str, params| {
            let project_id = host.bootstrap().unwrap().project_state.active_project_id;
            let response = host.dispatch_control(
                ControlRequest::new("residual-test", RequestOrigin::Agent, command, params)
                    .with_expected_project_id(project_id),
            );
            assert!(response.ok, "{command}: {:?}", response.error);
            response
        };
        let rebuild = || {
            let response = request("project.rebuild-score", json!({}));
            serde_json::from_value::<ScoreRebuild>(response.result.unwrap().value).unwrap()
        };
        request("project.import-score", json!({"path": score}));

        // Act and assert: a Project with nothing unreflected has no residual
        assert!(rebuild().residual.is_none());
        let imported = host.canonical_state().unwrap();
        let clip = imported.session.arrangement.midi_clips[0].clone();
        let note_id = |tick: u64| {
            clip.notes
                .iter()
                .find(|note| note.start_tick.0 == tick)
                .unwrap_or_else(|| panic!("no note at {tick}"))
                .id
                .clone()
        };
        assert_eq!(clip.notes.len(), 4);

        // Act: a person changes both occurrences to what the Score will say
        request(
            "clip.midi.note.update-many",
            json!({
                "clipId": clip.id,
                "updates": [
                    {"noteId": note_id(0), "patch": {"note": 62}},
                    {"noteId": note_id(1920), "patch": {"note": 62}},
                ],
            }),
        );
        std::fs::write(&score, shared_score_text("2")).unwrap();
        let matched_from = host.canonical_state().unwrap().history.head;
        let matched = rebuild();

        // Assert
        let state = host.canonical_state().unwrap();
        assert!(imported.history.head.number < state.history.head.number);
        assert_eq!(state.history.score_base.as_ref(), Some(&state.history.head));
        assert!(!state.history.unreflected);
        let matched_residual = matched.residual.expect("the rebuild left a residual");
        assert_eq!(matched_residual.from, matched_from);
        assert_eq!(matched_residual.to, state.history.head);
        assert!(matched_residual.changes.is_empty());

        // Act: the person changes one occurrence and the Score changes the shared melody
        request(
            "clip.midi.note.update",
            json!({"clipId": clip.id, "noteId": note_id(0), "patch": {"note": 64}}),
        );
        std::fs::write(&score, shared_score_text("3")).unwrap();
        let edited = host.canonical_state().unwrap();
        let rebuilt = rebuild();

        // Assert
        let residual = rebuilt.residual.expect("the rebuild left a residual");
        assert_eq!(residual.from.number, edited.history.head.number);
        assert_eq!(residual.to.number, edited.history.head.number + 1);
        assert_eq!(residual.changes.len(), 1);
        let ChangeSubject::Note {
            before: Some(before),
            after: Some(after),
            ..
        } = &residual.changes[0].change.subject
        else {
            panic!("expected a changed note, got {:?}", residual.changes[0]);
        };
        assert_eq!((before.start_tick, before.pitch), (1920, 62));
        assert_eq!(after.pitch, 64);
        assert!(residual.changes[0].position.is_some());
        assert!(residual.changes[0].location.is_none());

        host.shutdown();
        drop(host);
        let _ = std::fs::remove_dir_all(data_root);
    }
}
