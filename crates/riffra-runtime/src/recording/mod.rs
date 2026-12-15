pub(crate) mod application;
pub(crate) mod materialize;
pub(crate) mod repository {
    pub use riffra_host::recording::*;
}

pub use application::{
    RecordingContext, archive_recording, delete_recording, detect_duplicate_recordings,
    list_recordings, promote_recording, record_another_take, rename_recording, start_recording,
    stop_recording, tag_recording,
};
pub use materialize::midi_clip_for_take;
pub(crate) use repository::{
    archive, delete, detect_duplicates, list, media_paths, preflight_audio_paths, promote,
    referenced_asset_ids, rename, save_asset_ids, save_capture_completing,
    save_capture_finalization_failure, save_capture_start,
};
