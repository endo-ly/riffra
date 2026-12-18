//! Content-addressed cache of Pre-FX instrument audio for realtime synthesizer Tracks.

use riffra_catalog::plugins::catalog::same_plugin_path;
use riffra_core::{
    AutomationInterpolation, AutomationLane, AutomationTarget, CreativeSession,
    InstrumentControlEvent, InstrumentControlEventKind, InstrumentKeyswitch,
    InstrumentMidiSettings, KeySwitchMode, MidiClip, MidiEventKind, PlayableNotes, ProjectTimebase,
    Track, TrackInstrument, TrackInstrumentSource, TrackKind, Vst3Plugin,
};
use riffra_engine::execution::CachedInstrumentAudio;
use riffra_host::{read_wav_metadata, replace_file, write_atomic};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

const CACHE_SCHEMA_VERSION: u32 = 1;
const CACHE_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const CACHE_FOLDER: &str = "track-instruments";
const CACHE_KEY_LENGTH: usize = 64;

/// One Track to bake into the project cache before a render.
#[derive(Clone, Debug, PartialEq)]
pub struct CachedTrackSpec {
    pub(crate) track_id: riffra_core::TrackId,
    pub(crate) cache_key: String,
    pub(crate) end_tick: u64,
    pub(crate) tail_seconds: f64,
    pub(crate) sample_rate: u32,
    pub(crate) required_frames: u64,
    pub(crate) warm_up_seconds: f64,
}

/// A staged WAV file that becomes a cache entry when committed.
pub struct PendingCacheWrite {
    directory: PathBuf,
    key: String,
    path: PathBuf,
    published: bool,
}

impl PendingCacheWrite {
    /// Returns the path the renderer writes the cached WAV file to.
    pub fn wav_path(&self) -> &Path {
        &self.path
    }

    /// Publishes the staged WAV and its metadata, then collects over-limit entries.
    ///
    /// # Errors
    /// Returns an error when the staged audio is missing or does not match the
    /// requested rate and length, or when publishing the files fails.
    pub fn commit(self, target: &CachedTrackSpec, created_at_ms: u64) -> Result<(), String> {
        let (sample_rate, frames) = read_wav_metadata(&self.path)
            .map_err(|error| format!("cached instrument audio could not be read: {error}"))?;
        if sample_rate != target.sample_rate || frames < target.required_frames {
            return Err(
                "cached instrument audio does not match the requested sample rate or length."
                    .into(),
            );
        }
        let wav_path = self.directory.join(format!("{}.wav", self.key));
        let metadata_path = self.directory.join(format!("{}.meta.json", self.key));
        replace_file(&self.path, &wav_path)
            .map_err(|error| format!("cached instrument audio could not be published: {error}"))?;
        let mut pending = self;
        pending.published = true;
        let metadata = CacheMetadata {
            sample_rate,
            frames,
            end_tick: target.end_tick,
            tail_seconds: target.tail_seconds,
            created_at_ms,
            last_used_at_ms: created_at_ms,
        };
        let payload = serde_json::to_vec(&metadata)
            .map_err(|error| format!("cached instrument metadata could not be encoded: {error}"))?;
        write_atomic(&metadata_path, &payload)
            .map_err(|error| format!("cached instrument metadata could not be written: {error}"))?;
        if let Err(error) = collect_garbage(&pending.directory, CACHE_LIMIT_BYTES) {
            tracing::warn!(%error, "track instrument cache cleanup failed");
        }
        Ok(())
    }
}

impl Drop for PendingCacheWrite {
    fn drop(&mut self) {
        if !self.published
            && let Err(error) = fs::remove_file(&self.path)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(
                %error,
                path = %self.path.display(),
                "staged track instrument cache file cleanup failed"
            );
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CacheMetadata {
    sample_rate: u32,
    frames: u64,
    end_tick: u64,
    tail_seconds: f64,
    created_at_ms: u64,
    last_used_at_ms: u64,
}

#[derive(Default)]
struct GarbageEntry {
    last_used_at_ms: Option<u64>,
    size: u64,
}

/// Lists the Tracks whose Pre-FX instrument output belongs in the project cache.
///
/// # Errors
/// Returns an error when the plugin catalog cannot be read.
pub fn cache_targets(
    session: &CreativeSession,
    data_root: &Path,
    track_ids: &BTreeSet<riffra_core::TrackId>,
    sample_rate: u32,
    requested_end_tick: u64,
    tail_seconds: f64,
) -> Result<Vec<CachedTrackSpec>, String> {
    let catalog = riffra_catalog::plugins::load(data_root)
        .map_err(|error| format!("plugin catalog could not be read: {error}"))?;
    let end_tick = cache_end_tick(session, requested_end_tick);
    let required_frames = required_frames(
        &session.arrangement.timebase,
        end_tick,
        tail_seconds,
        sample_rate,
    );
    let mut targets = Vec::new();
    for track in &session.arrangement.tracks {
        if !track_ids.contains(&track.id) {
            continue;
        }
        let Some(spec) = track_target(
            session,
            track,
            &catalog,
            sample_rate,
            end_tick,
            tail_seconds,
            required_frames,
        ) else {
            continue;
        };
        targets.push(spec);
    }
    Ok(targets)
}

/// Loads and validates one cached Track instrument WAV.
///
/// An entry with missing, mismatched, or corrupt files is removed and reported
/// as a cache miss.
pub fn load_cached_instrument(
    project_dir: &Path,
    target: &CachedTrackSpec,
) -> Option<CachedInstrumentAudio> {
    let directory = cache_directory(project_dir);
    let wav_path = directory.join(format!("{}.wav", target.cache_key));
    let metadata_path = directory.join(format!("{}.meta.json", target.cache_key));
    let bytes = match fs::read(&metadata_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            remove_cache_files(&wav_path, &metadata_path);
            return None;
        }
        Err(error) => {
            tracing::warn!(%error, path = %metadata_path.display(), "track instrument cache metadata could not be read");
            remove_cache_files(&wav_path, &metadata_path);
            return None;
        }
    };
    let mut metadata: CacheMetadata = match serde_json::from_slice(&bytes) {
        Ok(metadata) => metadata,
        Err(error) => {
            tracing::warn!(%error, path = %metadata_path.display(), "track instrument cache metadata is invalid");
            remove_cache_files(&wav_path, &metadata_path);
            return None;
        }
    };
    let metadata_matches = metadata.sample_rate == target.sample_rate
        && metadata.end_tick == target.end_tick
        && metadata.tail_seconds.to_bits() == target.tail_seconds.to_bits();
    let wav_matches = read_wav_metadata(&wav_path).is_ok_and(|(sample_rate, frames)| {
        sample_rate == metadata.sample_rate
            && frames == metadata.frames
            && frames >= target.required_frames
    });
    if !metadata_matches || !wav_matches {
        remove_cache_files(&wav_path, &metadata_path);
        return None;
    }
    metadata.last_used_at_ms = riffra_core::now_ms();
    match serde_json::to_vec(&metadata) {
        Ok(payload) => {
            if let Err(error) = write_atomic(&metadata_path, &payload) {
                tracing::warn!(%error, path = %metadata_path.display(), "track instrument cache timestamp could not be written");
            }
        }
        Err(error) => {
            tracing::warn!(%error, "track instrument cache metadata could not be encoded");
        }
    }
    Some(CachedInstrumentAudio {
        path: wav_path,
        sample_rate: metadata.sample_rate,
        frames: metadata.frames,
    })
}

/// Claims a temporary WAV path in the project cache for one Track bake.
///
/// # Errors
/// Returns an error when the key is invalid or the cache folder cannot be written.
pub fn begin_cache_write(project_dir: &Path, key: &str) -> Result<PendingCacheWrite, String> {
    if !valid_cache_key(key) {
        return Err("track instrument cache key is invalid.".into());
    }
    let directory = cache_directory(project_dir);
    fs::create_dir_all(&directory)
        .map_err(|error| format!("track instrument cache folder could not be created: {error}"))?;
    loop {
        let path = directory.join(format!(".tmp-{}.wav", riffra_core::new_instance_id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => {
                return Ok(PendingCacheWrite {
                    directory,
                    key: key.to_owned(),
                    path,
                    published: false,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "track instrument staging file could not be created: {error}"
                ));
            }
        }
    }
}

fn cache_directory(project_dir: &Path) -> PathBuf {
    project_dir.join("cache").join(CACHE_FOLDER)
}

fn cache_end_tick(session: &CreativeSession, requested_end_tick: u64) -> u64 {
    let base = session
        .settings
        .mixdown
        .musical_end_tick
        .max(riffra_core::entire_arrangement_end_tick(session));
    base.max(requested_end_tick)
}

fn required_frames(
    timebase: &ProjectTimebase,
    end_tick: u64,
    tail_seconds: f64,
    sample_rate: u32,
) -> u64 {
    timebase
        .ticks_to_frames_between(0, end_tick, sample_rate)
        .saturating_add((tail_seconds.max(0.0) * f64::from(sample_rate)).round() as u64)
}

fn track_target(
    session: &CreativeSession,
    track: &Track,
    catalog: &[riffra_api::output::PluginEntry],
    sample_rate: u32,
    end_tick: u64,
    tail_seconds: f64,
    required_frames: u64,
) -> Option<CachedTrackSpec> {
    if track.kind != TrackKind::Instrument || !track.external_audio_source_track_ids.is_empty() {
        return None;
    }
    let instrument = track.instrument.as_ref()?;
    if instrument.bypassed {
        return None;
    }
    let TrackInstrumentSource::Vst3(plugin) = &instrument.source else {
        return None;
    };
    if plugin.disabled_placeholder {
        return None;
    }
    let entry = catalog.iter().find(|entry| {
        entry.realtime_warm_up_seconds.is_some() && same_plugin_path(&entry.path, &plugin.path)
    })?;
    let warm_up_seconds = entry.realtime_warm_up_seconds?;
    let cache_key = cache_key(&TrackCacheInput {
        session,
        track,
        instrument,
        plugin,
        plays_own_score: entry.plays_own_score,
        sample_rate,
        end_tick,
        tail_seconds,
    });
    Some(CachedTrackSpec {
        track_id: track.id.clone(),
        cache_key,
        end_tick,
        tail_seconds,
        sample_rate,
        required_frames,
        warm_up_seconds,
    })
}

struct TrackCacheInput<'a> {
    session: &'a CreativeSession,
    track: &'a Track,
    instrument: &'a TrackInstrument,
    plugin: &'a Vst3Plugin,
    plays_own_score: bool,
    sample_rate: u32,
    end_tick: u64,
    tail_seconds: f64,
}

fn cache_key(input: &TrackCacheInput<'_>) -> String {
    let TrackCacheInput {
        session,
        track,
        instrument,
        plugin,
        plays_own_score,
        sample_rate,
        end_tick,
        tail_seconds,
    } = input;
    let mut hash = CanonicalHash::new();
    hash.write_u32(CACHE_SCHEMA_VERSION);
    let normalized_path = Path::new(&plugin.path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(&plugin.path))
        .to_string_lossy()
        .into_owned();
    hash.write_str(&normalized_path);
    hash.write_optional_str(plugin.plugin_identifier.as_deref());
    match plugin.state_data.as_deref() {
        Some(state) => {
            hash.write_u8(1);
            hash.write_raw(&Sha256::digest(state.as_bytes()));
        }
        None => hash.write_u8(0),
    }
    hash.write_u64(plugin.parameter_values.len() as u64);
    for value in &plugin.parameter_values {
        hash.write_f32(*value);
    }
    hash.write_bool(*plays_own_score);
    write_midi_settings(&mut hash, &instrument.midi);
    if !*plays_own_score {
        write_midi_clips(&mut hash, session, track);
    }
    write_instrument_automation(&mut hash, session, &instrument.id);
    write_timebase(&mut hash, &session.arrangement.timebase);
    hash.write_u32(*sample_rate);
    hash.write_u64(*end_tick);
    hash.write_f64(*tail_seconds);
    hash.finish()
}

fn write_midi_settings(hash: &mut impl CanonicalWriter, settings: &InstrumentMidiSettings) {
    hash.write_u16(settings.transpose_semitones as u16);
    match &settings.playable_notes {
        None => hash.write_u8(0),
        Some(PlayableNotes::Range { start, end }) => {
            hash.write_u8(1);
            hash.write_u8(*start);
            hash.write_u8(*end);
        }
        Some(PlayableNotes::Set { notes }) => {
            hash.write_u8(2);
            let mut notes = notes.clone();
            notes.sort_unstable();
            hash.write_u64(notes.len() as u64);
            for note in notes {
                hash.write_u8(note);
            }
        }
    }
    let mut keyswitches = settings
        .keyswitches
        .iter()
        .map(encode_keyswitch)
        .collect::<Vec<_>>();
    keyswitches.sort_unstable();
    hash.write_u64(keyswitches.len() as u64);
    for keyswitch in keyswitches {
        hash.write_bytes(&keyswitch);
    }
}

fn encode_keyswitch(keyswitch: &InstrumentKeyswitch) -> Vec<u8> {
    let mut buffer = CanonicalBuffer::new();
    buffer.write_u8(keyswitch.note);
    buffer.write_str(&keyswitch.name);
    buffer.into_bytes()
}

fn write_midi_clips(hash: &mut impl CanonicalWriter, session: &CreativeSession, track: &Track) {
    let mut clips = session
        .arrangement
        .midi_clips
        .iter()
        .filter(|clip| clip.track_id == track.id && !clip.muted)
        .map(encode_midi_clip)
        .collect::<Vec<_>>();
    clips.sort_unstable();
    hash.write_u64(clips.len() as u64);
    for clip in clips {
        hash.write_bytes(&clip);
    }
}

fn encode_midi_clip(clip: &MidiClip) -> Vec<u8> {
    let mut buffer = CanonicalBuffer::new();
    buffer.write_u64(clip.start_tick.0);
    buffer.write_u64(clip.duration_ticks);
    buffer.write_bool(clip.loop_enabled);
    let mut notes = clip
        .notes
        .iter()
        .map(|note| {
            let mut buffer = CanonicalBuffer::new();
            buffer.write_optional_str(note.lyric.as_deref());
            buffer.write_u8(note.note);
            buffer.write_u64(note.start_tick.0);
            buffer.write_u64(note.duration_ticks);
            buffer.write_u8(note.velocity);
            buffer.write_u8(note.channel);
            buffer.into_bytes()
        })
        .collect::<Vec<_>>();
    notes.sort_unstable();
    buffer.write_u64(notes.len() as u64);
    for note in notes {
        buffer.write_bytes(&note);
    }
    let mut events = clip
        .events
        .iter()
        .map(|event| {
            let mut buffer = CanonicalBuffer::new();
            buffer.write_u8(match event.kind {
                MidiEventKind::ControlChange => 0,
                MidiEventKind::PitchBend => 1,
                MidiEventKind::ChannelPressure => 2,
            });
            buffer.write_u64(event.tick.0);
            buffer.write_u8(event.channel);
            buffer.write_u8(event.data1);
            buffer.write_u8(event.data2);
            buffer.into_bytes()
        })
        .collect::<Vec<_>>();
    events.sort_unstable();
    buffer.write_u64(events.len() as u64);
    for event in events {
        buffer.write_bytes(&event);
    }
    let mut controls = clip
        .instrument_control_events
        .iter()
        .map(encode_instrument_control)
        .collect::<Vec<_>>();
    controls.sort_unstable();
    buffer.write_u64(controls.len() as u64);
    for control in controls {
        buffer.write_bytes(&control);
    }
    buffer.into_bytes()
}

fn encode_instrument_control(event: &InstrumentControlEvent) -> Vec<u8> {
    let mut buffer = CanonicalBuffer::new();
    buffer.write_u64(event.tick.0);
    buffer.write_u32(event.source_order);
    match &event.kind {
        InstrumentControlEventKind::SustainPedal { down } => {
            buffer.write_u8(0);
            buffer.write_bool(*down);
        }
        InstrumentControlEventKind::PitchBend { value } => {
            buffer.write_u8(1);
            buffer.write_f32(*value);
        }
        InstrumentControlEventKind::ModWheel { value } => {
            buffer.write_u8(2);
            buffer.write_f32(*value);
        }
        InstrumentControlEventKind::Aftertouch { value } => {
            buffer.write_u8(3);
            buffer.write_f32(*value);
        }
        InstrumentControlEventKind::ParameterChange {
            parameter,
            native_value,
        } => {
            buffer.write_u8(4);
            buffer.write_str(parameter);
            buffer.write_f32(*native_value);
        }
        InstrumentControlEventKind::ParameterRamp {
            parameter,
            from_value,
            to_value,
            duration_ticks,
        } => {
            buffer.write_u8(5);
            buffer.write_str(parameter);
            buffer.write_f32(*from_value);
            buffer.write_f32(*to_value);
            buffer.write_u64(*duration_ticks);
        }
        InstrumentControlEventKind::KeySwitch { note, mode, down } => {
            buffer.write_u8(6);
            buffer.write_u8(*note);
            buffer.write_u8(match mode {
                KeySwitchMode::Hold => 0,
                KeySwitchMode::Latch => 1,
            });
            buffer.write_bool(*down);
        }
        InstrumentControlEventKind::ControlChange { number, value } => {
            buffer.write_u8(7);
            buffer.write_u8(*number);
            buffer.write_u8(*value);
        }
    }
    buffer.into_bytes()
}

fn write_instrument_automation(
    hash: &mut impl CanonicalWriter,
    session: &CreativeSession,
    device_id: &riffra_core::DeviceId,
) {
    let mut lanes = session
        .arrangement
        .automation_lanes
        .iter()
        .filter(|lane| {
            matches!(
                &lane.target,
                AutomationTarget::DeviceParameter { device_id: lane_device, .. }
                    if lane_device == device_id
            )
        })
        .map(encode_automation_lane)
        .collect::<Vec<_>>();
    lanes.sort_unstable();
    hash.write_u64(lanes.len() as u64);
    for lane in lanes {
        hash.write_bytes(&lane);
    }
}

fn encode_automation_lane(lane: &AutomationLane) -> Vec<u8> {
    let mut buffer = CanonicalBuffer::new();
    if let AutomationTarget::DeviceParameter { parameter_id, .. } = &lane.target {
        buffer.write_str(parameter_id);
    }
    match lane.interpolation {
        AutomationInterpolation::Linear => buffer.write_u8(0),
        AutomationInterpolation::Step => buffer.write_u8(1),
        AutomationInterpolation::LinearAmplitude { duration_seconds } => {
            buffer.write_u8(2);
            buffer.write_f64(duration_seconds);
        }
    }
    let mut points = lane
        .points
        .iter()
        .map(|point| (point.tick.0, point.value.to_bits()))
        .collect::<Vec<_>>();
    points.sort_unstable();
    buffer.write_u64(points.len() as u64);
    for (tick, value) in points {
        buffer.write_u64(tick);
        buffer.write_u64(value);
    }
    buffer.into_bytes()
}

fn write_timebase(hash: &mut impl CanonicalWriter, timebase: &ProjectTimebase) {
    hash.write_u32(timebase.ppq);
    hash.write_u64(timebase.tempo_changes.len() as u64);
    for change in &timebase.tempo_changes {
        hash.write_u64(change.tick);
        hash.write_f64(change.bpm);
    }
    hash.write_u64(timebase.time_signature_changes.len() as u64);
    for change in &timebase.time_signature_changes {
        hash.write_u64(change.tick);
        hash.write_u8(change.numerator);
        hash.write_u8(change.denominator);
    }
}

fn collect_garbage(directory: &Path, max_bytes: u64) -> Result<(), String> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "track instrument cache folder could not be read: {error}"
            ));
        }
    };
    let mut by_key: HashMap<String, GarbageEntry> = HashMap::new();
    for entry in entries {
        let entry = entry
            .map_err(|error| format!("track instrument cache entry could not be read: {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let (key, is_metadata) = if let Some(key) = name.strip_suffix(".meta.json") {
            (key, true)
        } else if let Some(key) = name.strip_suffix(".wav") {
            (key, false)
        } else {
            continue;
        };
        if !valid_cache_key(key) {
            continue;
        }
        let metadata = entry.metadata().map_err(|error| {
            format!("track instrument cache entry could not be inspected: {error}")
        })?;
        if !metadata.is_file() {
            continue;
        }
        let info = by_key.entry(key.to_owned()).or_default();
        info.size = info.size.saturating_add(metadata.len());
        if is_metadata
            && let Ok(bytes) = fs::read(entry.path())
            && let Ok(metadata) = serde_json::from_slice::<CacheMetadata>(&bytes)
        {
            info.last_used_at_ms = Some(metadata.last_used_at_ms);
        }
    }
    let mut total = by_key
        .values()
        .fold(0_u64, |total, entry| total.saturating_add(entry.size));
    if total <= max_bytes {
        return Ok(());
    }
    let mut entries = by_key
        .into_iter()
        .map(|(key, entry)| (key, entry.last_used_at_ms.unwrap_or(0), entry.size))
        .collect::<Vec<_>>();
    entries.sort_unstable_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    for (key, _, size) in entries {
        if total <= max_bytes {
            break;
        }
        let wav_path = directory.join(format!("{key}.wav"));
        let metadata_path = directory.join(format!("{key}.meta.json"));
        remove_cache_files(&wav_path, &metadata_path);
        total = total.saturating_sub(size);
    }
    Ok(())
}

fn remove_cache_files(wav_path: &Path, metadata_path: &Path) {
    for path in [wav_path, metadata_path] {
        if let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %path.display(), "track instrument cache file could not be removed");
        }
    }
}

fn valid_cache_key(key: &str) -> bool {
    key.len() == CACHE_KEY_LENGTH
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

trait CanonicalWriter {
    fn write_raw(&mut self, bytes: &[u8]);

    fn write_u8(&mut self, value: u8) {
        self.write_raw(&[value]);
    }

    fn write_bool(&mut self, value: bool) {
        self.write_u8(u8::from(value));
    }

    fn write_u16(&mut self, value: u16) {
        self.write_raw(&value.to_le_bytes());
    }

    fn write_u32(&mut self, value: u32) {
        self.write_raw(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.write_raw(&value.to_le_bytes());
    }

    fn write_f32(&mut self, value: f32) {
        self.write_u32(value.to_bits());
    }

    fn write_f64(&mut self, value: f64) {
        self.write_u64(value.to_bits());
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_u64(bytes.len() as u64);
        self.write_raw(bytes);
    }

    fn write_str(&mut self, value: &str) {
        self.write_bytes(value.as_bytes());
    }

    fn write_optional_str(&mut self, value: Option<&str>) {
        match value {
            Some(value) => {
                self.write_u8(1);
                self.write_str(value);
            }
            None => self.write_u8(0),
        }
    }
}

struct CanonicalHash(Sha256);

impl CanonicalWriter for CanonicalHash {
    fn write_raw(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }
}

impl CanonicalHash {
    fn new() -> Self {
        Self(Sha256::new())
    }

    fn finish(self) -> String {
        self.0
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

struct CanonicalBuffer(Vec<u8>);

impl CanonicalWriter for CanonicalBuffer {
    fn write_raw(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
}

impl CanonicalBuffer {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::output::{PluginEntry, PluginFormat, PluginRole, PluginScanState, ScanReport};
    use riffra_core::{
        EffectDevice, InternalEffect, InternalEffectType, MidiEvent, MidiEventKind, MidiNote,
        TimelineTick, TrackId,
    };
    use std::sync::Arc;

    struct TestProject {
        root: PathBuf,
        project_dir: PathBuf,
        plugin_path: PathBuf,
    }

    impl TestProject {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "riffra-track-instrument-cache-{}",
                riffra_core::new_instance_id()
            ));
            let project_dir = root.join("projects").join("project");
            let plugin_path = root.join("Voice.vst3");
            fs::create_dir_all(&project_dir).unwrap();
            fs::write(&plugin_path, b"plugin").unwrap();
            Self {
                root,
                project_dir,
                plugin_path,
            }
        }
    }

    impl Drop for TestProject {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn catalog_entry(
        path: &Path,
        warm_up_seconds: Option<f64>,
        plays_own_score: bool,
    ) -> PluginEntry {
        PluginEntry {
            id: "vst3-voice".into(),
            name: "Voice".into(),
            vendor: None,
            version: None,
            identifier: Some("com.test.voice".into()),
            format: PluginFormat::Vst3,
            role: Some(PluginRole::Instrument),
            path: path.to_string_lossy().into_owned(),
            bundle: false,
            modified_at_ms: None,
            scan_state: PluginScanState::Validated,
            realtime_warm_up_seconds: warm_up_seconds,
            plays_own_score,
        }
    }

    fn save_catalog(root: &Path, plugins: Vec<PluginEntry>) {
        riffra_catalog::plugins::save(
            root,
            &ScanReport {
                root: root.to_string_lossy().into_owned(),
                started_at_ms: 0,
                finished_at_ms: 0,
                plugins,
                issues: Vec::new(),
            },
        )
        .unwrap();
    }

    fn voice_track_id() -> TrackId {
        "track:voice".try_into().unwrap()
    }

    fn voice_session(project: &TestProject) -> CreativeSession {
        let mut session = CreativeSession::new(1);
        let mut track = Track::instrument(voice_track_id(), "Voice".into());
        let mut instrument = TrackInstrument::vst3_with_identifier(
            "instrument:voice".try_into().unwrap(),
            "Voice".into(),
            project.plugin_path.to_string_lossy().into_owned(),
            Some("com.test.voice".into()),
        )
        .unwrap();
        let plugin = instrument.as_vst3_mut().unwrap();
        plugin.state_data = Some(Arc::from("state-v1"));
        plugin.parameter_values = vec![0.5, 0.25];
        track.instrument = Some(instrument);
        session.arrangement.tracks.push(track);
        session.arrangement.midi_clips.push(MidiClip {
            id: "clip:voice".try_into().unwrap(),
            name: "Voice".into(),
            track_id: voice_track_id(),
            asset_id: None,
            start_tick: TimelineTick(0),
            duration_ticks: 1_920,
            notes: vec![MidiNote {
                lyric: Some("la".into()),
                id: "note:voice".into(),
                note: 60,
                start_tick: TimelineTick(0),
                duration_ticks: 480,
                velocity: 100,
                channel: 1,
            }],
            events: vec![MidiEvent {
                id: "event:voice".into(),
                kind: MidiEventKind::ControlChange,
                tick: TimelineTick(240),
                channel: 1,
                data1: 7,
                data2: 64,
            }],
            instrument_control_events: Vec::new(),
            muted: false,
            loop_enabled: false,
            recording_take_id: None,
        });
        session
    }

    fn targets(
        session: &CreativeSession,
        project: &TestProject,
        sample_rate: u32,
        requested_end_tick: u64,
        tail_seconds: f64,
    ) -> Vec<CachedTrackSpec> {
        cache_targets(
            session,
            &project.root,
            &BTreeSet::from([voice_track_id()]),
            sample_rate,
            requested_end_tick,
            tail_seconds,
        )
        .unwrap()
    }

    fn write_wav(path: &Path, sample_rate: u32, frames: u32) {
        let data_len = frames * 4;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        bytes.extend_from_slice(&4_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.resize(bytes.len() + data_len as usize, 0);
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn keys_only_the_pre_fx_inputs_of_cached_tracks() {
        // Arrange
        let project = TestProject::new();
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, Some(2.0), false)],
        );
        let session = voice_session(&project);

        // Act
        let first = targets(&session, &project, 48_000, 0, 0.5);
        let key = first[0].cache_key.clone();

        // Assert
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].end_tick, 1_920);
        assert_eq!(first[0].required_frames, 72_000);
        assert_eq!(first[0].warm_up_seconds, 2.0);
        assert!(valid_cache_key(&key));

        let mut downstream = session.clone();
        downstream.arrangement.tracks[0].gain_db = -6.0;
        downstream.arrangement.tracks[0].pan = 0.5;
        downstream.arrangement.tracks[0].effects.push(
            EffectDevice::internal(
                "device:eq".try_into().unwrap(),
                "EQ".into(),
                InternalEffect::new(InternalEffectType::Eq),
            )
            .unwrap(),
        );
        downstream.arrangement.tracks.push(Track::audio(
            "track:other".try_into().unwrap(),
            "Other".into(),
        ));
        assert_eq!(
            targets(&downstream, &project, 48_000, 0, 0.5)[0].cache_key,
            key
        );

        let mut state = session.clone();
        state.arrangement.tracks[0]
            .instrument
            .as_mut()
            .and_then(TrackInstrument::as_vst3_mut)
            .unwrap()
            .state_data = Some(Arc::from("state-v2"));
        assert_ne!(targets(&state, &project, 48_000, 0, 0.5)[0].cache_key, key);

        let mut tempo = session.clone();
        tempo.arrangement.timebase.tempo_changes[0].bpm = 90.0;
        assert_ne!(targets(&tempo, &project, 48_000, 0, 0.5)[0].cache_key, key);
        assert_ne!(
            targets(&session, &project, 44_100, 0, 0.5)[0].cache_key,
            key
        );
        let extended = targets(&session, &project, 48_000, 3_840, 0.5);
        assert_eq!(extended[0].end_tick, 3_840);
        assert_eq!(extended[0].required_frames, 120_000);
        assert_ne!(extended[0].cache_key, key);
        assert_ne!(
            targets(&session, &project, 48_000, 0, 1.0)[0].cache_key,
            key
        );

        let mut midi = session.clone();
        midi.arrangement.midi_clips[0].notes[0].note = 61;
        assert_ne!(targets(&midi, &project, 48_000, 0, 0.5)[0].cache_key, key);

        // A plugin that owns its score ignores MIDI clip content.
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, Some(2.0), true)],
        );
        let own_score = targets(&session, &project, 48_000, 0, 0.5);
        let own_score_midi = targets(&midi, &project, 48_000, 0, 0.5);
        assert_ne!(own_score[0].cache_key, key);
        assert_eq!(own_score[0].cache_key, own_score_midi[0].cache_key);
    }

    #[test]
    fn selects_only_realtime_vst3_instrument_tracks_without_external_inputs() {
        // Arrange
        let project = TestProject::new();
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, Some(2.0), false)],
        );
        let session = voice_session(&project);
        let track_ids = BTreeSet::from([voice_track_id()]);
        let select = |session: &CreativeSession| {
            cache_targets(session, &project.root, &track_ids, 48_000, 0, 0.5)
                .unwrap()
                .len()
        };

        // Assert
        assert_eq!(select(&session), 1);
        let mut bypassed = session.clone();
        bypassed.arrangement.tracks[0]
            .instrument
            .as_mut()
            .unwrap()
            .bypassed = true;
        assert_eq!(select(&bypassed), 0);
        let mut external = session.clone();
        external.arrangement.tracks[0].external_audio_source_track_ids =
            vec!["track:source".try_into().unwrap()];
        assert_eq!(select(&external), 0);
        let mut audio = session.clone();
        audio.arrangement.tracks[0].kind = TrackKind::Audio;
        assert_eq!(select(&audio), 0);
        assert_eq!(
            cache_targets(
                &session,
                &project.root,
                &BTreeSet::from(["track:other".try_into().unwrap()]),
                48_000,
                0,
                0.5,
            )
            .unwrap()
            .len(),
            0
        );
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, None, false)],
        );
        assert_eq!(select(&session), 0);
    }

    #[test]
    fn validates_cached_audio_and_removes_corrupt_entries() {
        // Arrange
        let project = TestProject::new();
        save_catalog(
            &project.root,
            vec![catalog_entry(&project.plugin_path, Some(2.0), false)],
        );
        let session = voice_session(&project);
        let target = targets(&session, &project, 48_000, 0, 0.5).remove(0);
        let directory = cache_directory(&project.project_dir);
        let wav_path = directory.join(format!("{}.wav", target.cache_key));
        let metadata_path = directory.join(format!("{}.meta.json", target.cache_key));

        let pending = begin_cache_write(&project.project_dir, &target.cache_key).unwrap();
        let temporary_path = pending.wav_path().to_path_buf();
        write_wav(
            &temporary_path,
            target.sample_rate,
            target.required_frames as u32,
        );
        pending.commit(&target, 1_000).unwrap();
        assert!(!temporary_path.exists());
        assert!(wav_path.is_file() && metadata_path.is_file());

        // Act
        let before = riffra_core::now_ms();
        let loaded = load_cached_instrument(&project.project_dir, &target).unwrap();

        // Assert
        assert_eq!(loaded.path, wav_path);
        assert_eq!(loaded.sample_rate, target.sample_rate);
        assert_eq!(loaded.frames, target.required_frames);
        let metadata: CacheMetadata =
            serde_json::from_slice(&fs::read(&metadata_path).unwrap()).unwrap();
        assert!(metadata.last_used_at_ms >= before);
        assert_eq!(metadata.created_at_ms, 1_000);

        write_wav(&wav_path, 44_100, target.required_frames as u32);
        assert!(load_cached_instrument(&project.project_dir, &target).is_none());
        assert!(!wav_path.exists() && !metadata_path.exists());

        let pending = begin_cache_write(&project.project_dir, &target.cache_key).unwrap();
        let temporary_path = pending.wav_path().to_path_buf();
        fs::write(&temporary_path, b"not a wav").unwrap();
        assert!(pending.commit(&target, 2_000).is_err());
        assert!(!temporary_path.exists());
        assert!(!wav_path.exists() && !metadata_path.exists());
    }

    #[test]
    fn collects_least_recently_used_entries_over_the_size_limit() {
        // Arrange
        let project = TestProject::new();
        let directory = cache_directory(&project.project_dir);
        let keys = [1_u64, 2, 3].map(|value| format!("{value:064x}"));
        for (index, key) in keys.iter().enumerate() {
            let target = CachedTrackSpec {
                track_id: voice_track_id(),
                cache_key: key.clone(),
                end_tick: 0,
                tail_seconds: 0.5,
                sample_rate: 48_000,
                required_frames: 0,
                warm_up_seconds: 1.0,
            };
            let pending = begin_cache_write(&project.project_dir, key).unwrap();
            write_wav(pending.wav_path(), 48_000, 1_024);
            pending.commit(&target, 1_000 * (index as u64 + 1)).unwrap();
        }
        let entry_size = |key: &str| {
            fs::metadata(directory.join(format!("{key}.wav")))
                .unwrap()
                .len()
                + fs::metadata(directory.join(format!("{key}.meta.json")))
                    .unwrap()
                    .len()
        };
        let total: u64 = keys.iter().map(|key| entry_size(key)).sum();

        // Act
        collect_garbage(&directory, total - entry_size(&keys[0])).unwrap();

        // Assert
        assert!(!directory.join(format!("{}.wav", keys[0])).exists());
        assert!(!directory.join(format!("{}.meta.json", keys[0])).exists());
        for key in &keys[1..] {
            assert!(directory.join(format!("{key}.wav")).is_file());
            assert!(directory.join(format!("{key}.meta.json")).is_file());
        }
    }
}
