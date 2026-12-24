use riffra_api::output::{EventsExport, ProjectExport, ProjectState, ProjectSummary};
use riffra_api::params::ProjectExportEventsParams;
use riffra_core::{CreativeSession, LoadedProject, WorkState};
use riffra_host::{LibraryDb, ProjectFiles, ProjectStore};
use riffra_score::instrument::InstrumentDefinitions;
use std::path::Path;

pub(crate) fn state(
    project_store: &ProjectStore,
    project_id: &str,
) -> Result<ProjectState, String> {
    Ok(ProjectState {
        active_project_id: project_id.to_owned(),
        projects: project_store
            .list()
            .map_err(|error| error.to_string())?
            .into_iter()
            .map(|summary| ProjectSummary {
                project_id: summary.project_id,
                name: summary.name,
                updated_at_ms: summary.updated_at_ms,
                error: summary.error,
            })
            .collect(),
    })
}

pub(crate) struct PreparedActivation {
    pub loaded: LoadedProject,
    pub storage: ProjectFiles,
    pub project_state: ProjectState,
}

pub(crate) fn prepare(
    project_store: &ProjectStore,
    project_id: &str,
) -> Result<PreparedActivation, String> {
    let storage = project_store
        .project_files(project_id)
        .map_err(|error| error.to_string())?;
    let loaded = storage.load().map_err(|error| error.to_string())?;
    let project_state = state(project_store, project_id)?;
    Ok(PreparedActivation {
        loaded,
        storage,
        project_state,
    })
}

pub fn export(
    db: &LibraryDb,
    session: &CreativeSession,
    work: &WorkState,
    exported_at_ms: u64,
    output: &Path,
) -> Result<ProjectExport, String> {
    riffra_host::export_project(db, session, work, exported_at_ms, output).map(|result| {
        ProjectExport {
            path: result.path,
            session_id: result.session_id,
            exported_at_ms: result.exported_at_ms,
            asset_count: result.asset_count,
        }
    })
}

pub fn import(db: &LibraryDb, path: &Path) -> Result<(CreativeSession, WorkState), String> {
    riffra_host::import_project(db, path)
}

/// Writes the events of one built-in Instrument Track over the requested range.
pub(crate) fn export_events(
    session: &CreativeSession,
    work: &WorkState,
    definitions: &InstrumentDefinitions<'_>,
    params: &ProjectExportEventsParams,
) -> Result<EventsExport, String> {
    let (start_tick, end_tick) = crate::render::resolve_range(session, work, &params.range)?;
    riffra_score::events::export(session, start_tick..end_tick, definitions, params)
}

pub(crate) fn export_midi(
    session: &CreativeSession,
    params: &riffra_api::params::MidiExportParams,
) -> Result<riffra_api::output::MidiExport, String> {
    let arrangement = &session.arrangement;
    let (clips, origin, end) = match (&params.clip_id, &params.track_id) {
        (Some(id), None) => {
            let clip = arrangement
                .midi_clips
                .iter()
                .find(|clip| &clip.id == id)
                .ok_or_else(|| format!("midi clip '{id}' is not registered"))?;
            let end = clip
                .start_tick
                .0
                .checked_add(clip.duration_ticks)
                .ok_or("clip end overflow")?;
            (vec![(clip, 0)], clip.start_tick.0, Some(end))
        }
        (None, Some(id)) => {
            if !arrangement.tracks.iter().any(|track| &track.id == id) {
                return Err(format!("track '{id}' is not registered"));
            }
            (
                arrangement
                    .midi_clips
                    .iter()
                    .filter(|clip| &clip.track_id == id)
                    .map(|clip| (clip, clip.start_tick.0))
                    .collect(),
                0,
                None,
            )
        }
        _ => return Err("select exactly one MIDI clip or track".into()),
    };
    let bytes = riffra_host::encode_smf(&arrangement.timebase, &clips, origin, end)?;
    std::fs::write(&params.output, bytes)
        .map_err(|error| format!("could not write MIDI file: {error}"))?;
    Ok(riffra_api::output::MidiExport {
        path: params.output.to_string_lossy().into_owned(),
        note_count: clips.iter().map(|(clip, _)| clip.notes.len()).sum(),
    })
}
