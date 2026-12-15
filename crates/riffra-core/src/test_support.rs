//! Scaffolding for the unit tests of this crate.

use crate::app::AppCore;
use crate::domain::ids::{
    AutomationLaneId, ClipId, DeviceId, RecordingSessionId, SendId, SidechainSendId, TakeId,
    TrackId,
};
use crate::domain::revision::{CommitSource, HistoryIndex, Origin, RevisionMeta, RevisionNumber};
use crate::domain::{CreativeSession, WorkState};
use crate::ports::{PortError, ProjectStorage};
use std::collections::BTreeMap;
use std::sync::Mutex;

pub(crate) fn track_id(value: &str) -> TrackId {
    TrackId::new(value).unwrap()
}

pub(crate) fn clip_id(value: &str) -> ClipId {
    ClipId::new(value).unwrap()
}

pub(crate) fn device_id(value: &str) -> DeviceId {
    DeviceId::new(value).unwrap()
}

pub(crate) fn send_id(value: &str) -> SendId {
    SendId::new(value).unwrap()
}

pub(crate) fn sidechain_send_id(value: &str) -> SidechainSendId {
    SidechainSendId::new(value).unwrap()
}

pub(crate) fn take_id(value: &str) -> TakeId {
    TakeId::new(value).unwrap()
}

pub(crate) fn recording_session_id(value: &str) -> RecordingSessionId {
    RecordingSessionId::new(value).unwrap()
}

pub(crate) fn automation_lane_id(value: &str) -> AutomationLaneId {
    AutomationLaneId::new(value).unwrap()
}

/// Returns the commit source of an edit a test applies.
pub(crate) fn commit_source() -> CommitSource {
    CommitSource::new(Origin::Agent, "test")
}

/// Returns the canonical state of a test project that starts at sequence 0.
pub(crate) fn app_core(session: CreativeSession) -> AppCore {
    let work = WorkState::for_song(&session);
    AppCore::detached("project:test".into(), session, work, 0)
}

#[derive(Default)]
struct MemoryState {
    revisions: BTreeMap<RevisionNumber, CreativeSession>,
    history: Option<HistoryIndex>,
    work: Option<WorkState>,
    revision_writes: usize,
    work_writes: usize,
    failing: bool,
}

/// A storage that keeps every written revision, index, and work state in memory.
#[derive(Default)]
pub(crate) struct MemoryStorage {
    state: Mutex<MemoryState>,
}

impl MemoryStorage {
    /// Makes every later write fail, or succeed again.
    pub(crate) fn set_failing(&self, failing: bool) {
        self.state.lock().unwrap().failing = failing;
    }

    /// Returns how many revision documents were written.
    pub(crate) fn revision_writes(&self) -> usize {
        self.state.lock().unwrap().revision_writes
    }

    /// Returns how many times the work state was written.
    pub(crate) fn work_writes(&self) -> usize {
        self.state.lock().unwrap().work_writes
    }

    /// Returns the last history index written.
    pub(crate) fn history(&self) -> Option<HistoryIndex> {
        self.state.lock().unwrap().history.clone()
    }

    /// Returns the song of the head revision of the last history written.
    pub(crate) fn head_session(&self) -> CreativeSession {
        let state = self.state.lock().unwrap();
        let number = state.history.as_ref().unwrap().head().number;
        state.revisions[&number].clone()
    }
}

fn check_writable(state: &MemoryState) -> Result<(), PortError> {
    if state.failing {
        Err(PortError::Storage("disk full".into()))
    } else {
        Ok(())
    }
}

impl ProjectStorage for MemoryStorage {
    fn write_revision(
        &self,
        meta: &RevisionMeta,
        session: &CreativeSession,
    ) -> Result<(), PortError> {
        let mut state = self.state.lock().unwrap();
        check_writable(&state)?;
        state.revisions.insert(meta.number, session.clone());
        state.revision_writes += 1;
        Ok(())
    }

    fn read_revision(&self, number: RevisionNumber) -> Result<CreativeSession, PortError> {
        self.state
            .lock()
            .unwrap()
            .revisions
            .get(&number)
            .cloned()
            .ok_or_else(|| PortError::Storage(format!("revision {number} is missing")))
    }

    fn write_history(&self, index: &HistoryIndex) -> Result<(), PortError> {
        let mut state = self.state.lock().unwrap();
        check_writable(&state)?;
        state.history = Some(index.clone());
        Ok(())
    }

    fn write_work(&self, work: &WorkState) -> Result<(), PortError> {
        let mut state = self.state.lock().unwrap();
        check_writable(&state)?;
        state.work = Some(work.clone());
        state.work_writes += 1;
        Ok(())
    }

    fn check_new_references(
        &self,
        _: &CreativeSession,
        _: &CreativeSession,
    ) -> Result<(), PortError> {
        Ok(())
    }
}
