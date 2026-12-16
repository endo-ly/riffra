/// A storage that keeps nothing, for building a candidate that the Project's own
/// core commits afterwards.
pub(crate) struct ScratchStorage;

impl riffra_core::ports::ProjectStorage for ScratchStorage {
    fn write_revision(
        &self,
        _meta: &riffra_core::RevisionMeta,
        _session: &riffra_core::CreativeSession,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }

    fn read_revision(
        &self,
        number: riffra_core::RevisionNumber,
    ) -> Result<riffra_core::CreativeSession, riffra_core::ports::PortError> {
        Err(riffra_core::ports::PortError::Storage(format!(
            "revision {number} is not stored"
        )))
    }

    fn write_history(
        &self,
        _index: &riffra_core::HistoryIndex,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }

    fn write_work(
        &self,
        _work: &riffra_core::WorkState,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }

    fn check_new_references(
        &self,
        _previous: &riffra_core::CreativeSession,
        _candidate: &riffra_core::CreativeSession,
    ) -> Result<(), riffra_core::ports::PortError> {
        Ok(())
    }
}
