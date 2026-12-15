use riffra_core::{ClipId, DeviceId, TrackId};

pub(crate) fn track_id(value: &str) -> TrackId {
    TrackId::new(value).unwrap()
}

pub(crate) fn clip_id(value: &str) -> ClipId {
    ClipId::new(value).unwrap()
}

pub(crate) fn device_id(value: &str) -> DeviceId {
    DeviceId::new(value).unwrap()
}
