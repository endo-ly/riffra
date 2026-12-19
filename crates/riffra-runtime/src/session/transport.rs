//! Host adapters from Core session and transport decisions to the runtime.

use crate::session::adapter::AdapterError;
use crate::session::context::SessionContext;
use riffra_core::{CreativeSession, WorkState};
use riffra_engine::RuntimeDriver;
use riffra_engine::execution::project_session;
use std::sync::Arc;

pub fn sync_arrangement_runtime<D: RuntimeDriver>(
    context: &SessionContext<'_, D>,
) -> Result<riffra_api::output::RuntimeProjectionStatus, String> {
    let canonical = context.project.read().canonical.clone();
    let mut projected = project_session(
        &context.library_db,
        context.built_in_instruments,
        &canonical.project_id,
        &canonical.session,
        &canonical.work,
        &context.audio.query().quarantined_plugin_paths(),
    )?;
    context
        .plugin_observations
        .inject_timeline_tokens(&mut projected, context.audio.query().runtime_generation());
    context
        .runtime
        .apply_and_wait(
            Arc::new(projected),
            riffra_core::ProjectionKey {
                sequence: canonical.sequence,
                session_revision: canonical.session.arrangement.revision,
            },
        )
        .map_err(|error| error.to_string())
}

/// Prepares a proposed Arrangement graph before its Session becomes
/// canonical. The expected sequence prevents a candidate built from a stale
/// Session from becoming the active Runtime projection.
pub fn prepare_arrangement_candidate<D: RuntimeDriver>(
    context: &SessionContext<'_, D>,
    candidate: &CreativeSession,
    work: &WorkState,
    expected_sequence: u64,
) -> Result<riffra_api::output::RuntimeProjectionStatus, AdapterError> {
    let current = context.project.read().canonical.clone();
    if current.project_id != context.snapshot.project_id {
        return Err(AdapterError::ProjectConflict {
            expected_project_id: context.snapshot.project_id.clone(),
            current_project_id: current.project_id,
        });
    }
    if current.sequence != expected_sequence {
        return Err(AdapterError::Conflict {
            expected_sequence,
            current_sequence: current.sequence,
        });
    }
    let mut projected = project_session(
        &context.library_db,
        context.built_in_instruments,
        &context.snapshot.project_id,
        candidate,
        work,
        &context.audio.query().quarantined_plugin_paths(),
    )?;
    context
        .plugin_observations
        .inject_timeline_tokens(&mut projected, context.audio.query().runtime_generation());
    context
        .runtime
        .apply_candidate_and_wait(
            Arc::new(projected),
            riffra_core::ProjectionKey {
                sequence: expected_sequence.saturating_add(1),
                session_revision: candidate.arrangement.revision,
            },
        )
        .map_err(|error| AdapterError::runtime(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{Track, TrackInstrument};

    #[test]
    fn missing_track_plugin_is_projected_as_a_runtime_placeholder() {
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument("track:synth".try_into().unwrap(), "Synth".into());
        track.instrument = Some(
            TrackInstrument::vst3(
                "device:missing".try_into().unwrap(),
                "Missing Synth".into(),
                r"C:\missing\Synth.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);

        let resource_root =
            std::env::temp_dir().join(format!("riffra-transport-builtins-{}", std::process::id()));
        std::fs::create_dir_all(&resource_root).unwrap();
        std::fs::write(
            resource_root.join("manifest.json"),
            br#"{"sourceRelease":"vtest","presets":[]}"#,
        )
        .unwrap();
        let catalog =
            riffra_catalog::instrument::BuiltInInstrumentCatalog::load(&resource_root).unwrap();
        let work = WorkState::for_song(&session);
        let library_db = riffra_host::LibraryDb::open(&resource_root).unwrap();
        let projection =
            project_session(&library_db, &catalog, "project", &session, &work, &[]).unwrap();

        assert_eq!(
            projection
                .diagnostics
                .missing_device_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            ["device:missing"]
        );
        assert!(projection.snapshot.graph.tracks[0].instrument.is_none());
        assert!(
            !session.arrangement.tracks[0]
                .instrument
                .as_ref()
                .unwrap()
                .as_vst3()
                .unwrap()
                .disabled_placeholder
        );
        let _ = std::fs::remove_dir_all(resource_root);
    }
}
