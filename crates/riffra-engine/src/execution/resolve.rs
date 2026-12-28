use super::{ProjectedTimeline, project};
use riffra_catalog::instrument::BuiltInInstrumentCatalog;
use riffra_core::{
    AssetId, AudioClip, CreativeSession, ProjectTimebase, TickRange, TimelineTick, Track,
    TrackInstrument, WorkState,
};
use riffra_host::LibraryDb;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Track that carries the audio of a rendered audition.
const AUDITION_TRACK_ID: &str = "audition:track";
/// Clip that places the rendered audition at its range.
const AUDITION_CLIP_ID: &str = "audition:clip";

/// Pre-FX instrument audio cached for one Track and projected as a Track audio clip.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CachedInstrumentAudio {
    /// Path of the cached WAV file.
    pub path: PathBuf,
    /// Sample rate of the cached WAV file.
    pub sample_rate: u32,
    /// Timeline tick the audio starts playing at.
    pub start_tick: u64,
    /// Frame of the WAV file heard at `start_tick`.
    pub source_start_frame: u64,
    /// Frame of the WAV file playback ends before.
    pub source_end_frame: u64,
}

/// External resources available to an execution-graph projection.
pub struct ResolvedResources {
    pub(super) audio_paths: HashMap<riffra_core::AssetId, PathBuf>,
    pub(super) existing_plugin_paths: HashSet<String>,
    pub(super) built_in_base_dirs: HashMap<String, PathBuf>,
    pub(super) data_root: PathBuf,
    /// Instrument plugin paths the catalog marks as singing from their own score; their Tracks
    /// send them no MIDI clip notes.
    pub(super) own_score_plugin_paths: HashSet<String>,
    /// Plugin paths excluded because they crashed this Runtime session's audio
    /// engine. Empty for offline rendering.
    pub(super) quarantined_plugin_paths: Vec<String>,
    /// Pre-FX instrument audio that replaces each cached Track's instrument.
    pub(super) cached_instrument_audio: HashMap<riffra_core::TrackId, CachedInstrumentAudio>,
}

impl ResolvedResources {
    /// Registers cached Pre-FX instrument audio for one Track.
    pub fn insert_cached_instrument_audio(
        &mut self,
        track_id: riffra_core::TrackId,
        audio: CachedInstrumentAudio,
    ) {
        self.cached_instrument_audio.insert(track_id, audio);
    }
}

/// Resolves the plugin paths referenced by one effect chain.
pub(super) fn resolve_effects(
    data_root: &Path,
    effects: &[riffra_core::EffectDevice],
) -> ResolvedResources {
    let mut existing_plugin_paths = HashSet::new();
    for plugin in effects
        .iter()
        .filter_map(riffra_core::EffectDevice::as_vst3)
    {
        record_existing_plugin(&mut existing_plugin_paths, plugin);
    }
    ResolvedResources {
        audio_paths: HashMap::new(),
        existing_plugin_paths,
        built_in_base_dirs: HashMap::new(),
        data_root: data_root.to_path_buf(),
        own_score_plugin_paths: HashSet::new(),
        quarantined_plugin_paths: Vec::new(),
        cached_instrument_audio: HashMap::new(),
    }
}

/// Records a plugin path that can be loaded into the execution graph.
fn record_existing_plugin(existing: &mut HashSet<String>, plugin: &riffra_core::Vst3Plugin) {
    if plugin.disabled_placeholder
        || existing.contains(&plugin.path)
        || !Path::new(&plugin.path).exists()
    {
        return;
    }
    existing.insert(plugin.path.clone());
}

/// Resolves only resources referenced by the current session.
pub fn resolve(
    db: &LibraryDb,
    catalog: &BuiltInInstrumentCatalog,
    session: &CreativeSession,
) -> Result<ResolvedResources, String> {
    let data_root = db.data_root();
    let mut audio_paths = HashMap::new();
    if !session.arrangement.audio_clips.is_empty() {
        let ids = session
            .arrangement
            .audio_clips
            .iter()
            .map(|clip| clip.asset_id.clone())
            .collect();
        for (id, path) in riffra_host::resolve_content_locations(db, &ids)? {
            let path = PathBuf::from(path);
            if path.is_file() {
                audio_paths.insert(id, path);
            }
        }
    }

    let own_score_paths = riffra_catalog::plugins::catalog::own_score_paths(data_root)
        .map_err(|error| format!("plugin catalog could not be read: {error}"))?;
    let mut own_score_plugin_paths = HashSet::new();
    let mut existing_plugin_paths = HashSet::new();
    let mut built_in_base_dirs = HashMap::new();
    for track in &session.arrangement.tracks {
        if let Some(plugin) = track.instrument.as_ref().and_then(TrackInstrument::as_vst3)
            && own_score_paths
                .iter()
                .any(|path| riffra_catalog::plugins::catalog::same_plugin_path(path, &plugin.path))
        {
            own_score_plugin_paths.insert(plugin.path.clone());
        }
        let plugins = track
            .effects
            .iter()
            .filter_map(riffra_core::EffectDevice::as_vst3)
            .chain(track.instrument.as_ref().and_then(TrackInstrument::as_vst3));
        for plugin in plugins {
            record_existing_plugin(&mut existing_plugin_paths, plugin);
        }
        if let Some(preset_id) = track
            .instrument
            .as_ref()
            .and_then(TrackInstrument::built_in_preset_id)
            && let Ok(definition) = catalog.resolve(preset_id)
        {
            built_in_base_dirs.insert(preset_id.to_owned(), definition.base_dir.clone());
        }
    }

    for effect in session
        .arrangement
        .mixer
        .buses
        .iter()
        .flat_map(|bus| &bus.effects)
        .chain(&session.arrangement.mixer.master_effects)
    {
        if let Some(plugin) = effect.as_vst3() {
            record_existing_plugin(&mut existing_plugin_paths, plugin);
        }
    }

    Ok(ResolvedResources {
        audio_paths,
        existing_plugin_paths,
        built_in_base_dirs,
        data_root: data_root.to_path_buf(),
        own_score_plugin_paths,
        quarantined_plugin_paths: Vec::new(),
        cached_instrument_audio: HashMap::new(),
    })
}

/// Projects one rendered audition file as the song the Host plays.
///
/// The clip reads the file through an Asset ID that is resolved here instead of
/// being registered, so an audition leaves neither an Asset nor a Render behind.
/// Mute, solo, and effects of the Project are already in the audio, which is why
/// the projected song holds one neutral Track and `work` applies without its
/// Track and Bus settings.
///
/// # Errors
///
/// Returns an error when the rendered file has no name, its WAV header cannot be
/// read, or its name is not a valid Asset ID.
pub fn project_audition_audio(
    data_root: &Path,
    project_id: &str,
    timebase: &ProjectTimebase,
    work: &WorkState,
    range: TickRange,
    audio: &Path,
) -> Result<ProjectedTimeline, String> {
    let (sample_rate, frames) = riffra_host::read_wav_metadata(audio)?;
    let file_name = audio
        .file_name()
        .ok_or_else(|| format!("audition audio has no file name: {}", audio.display()))?
        .to_string_lossy()
        .into_owned();
    let asset_id = AssetId::from_normalized(format!("audition:{file_name}"))
        .map_err(|error| error.to_string())?;
    let mut session = CreativeSession::new(0);
    session.arrangement.timebase = timebase.clone();
    let track_id =
        riffra_core::TrackId::new(AUDITION_TRACK_ID).map_err(|error| error.to_string())?;
    let clip_id = riffra_core::ClipId::new(AUDITION_CLIP_ID).map_err(|error| error.to_string())?;
    session
        .arrangement
        .tracks
        .push(Track::audio(track_id.clone(), "Audition".into()));
    session.arrangement.audio_clips.push(AudioClip::full_source(
        clip_id,
        file_name,
        track_id,
        asset_id.clone(),
        TimelineTick(range.start_tick),
        sample_rate,
        frames,
    ));
    let mut audition_work = work.clone();
    audition_work.tracks.clear();
    audition_work.buses.clear();
    let resources = ResolvedResources {
        audio_paths: HashMap::from([(asset_id, audio.to_path_buf())]),
        existing_plugin_paths: HashSet::new(),
        built_in_base_dirs: HashMap::new(),
        data_root: data_root.to_path_buf(),
        own_score_plugin_paths: HashSet::new(),
        quarantined_plugin_paths: Vec::new(),
        cached_instrument_audio: HashMap::new(),
    };
    project(project_id, &session, &audition_work, &resources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{Track, TrackInstrument};
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    impl ResolvedResources {
        pub(crate) fn for_projection(
            data_root: PathBuf,
            audio_paths: HashMap<riffra_core::AssetId, PathBuf>,
            existing_plugin_paths: HashSet<String>,
            built_in_base_dirs: HashMap<String, PathBuf>,
        ) -> Self {
            Self {
                audio_paths,
                existing_plugin_paths,
                built_in_base_dirs,
                data_root,
                own_score_plugin_paths: HashSet::new(),
                quarantined_plugin_paths: Vec::new(),
                cached_instrument_audio: HashMap::new(),
            }
        }
    }

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            let suffix = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!("riffra-execution-resolve-{suffix}"));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn resolves_only_referenced_resources_that_exist() {
        let root = TempRoot::new();
        let audio = root.0.join("audio.wav");
        let missing_audio = root.0.join("missing-audio.wav");
        let plugin = root.0.join("plugin.vst3");
        let preset_root = root.0.join("preset");
        fs::write(&audio, b"wave").unwrap();
        fs::write(&missing_audio, b"wave").unwrap();
        fs::write(&plugin, b"plugin").unwrap();
        fs::create_dir_all(&preset_root).unwrap();
        let db = riffra_host::LibraryDb::open(&root.0).unwrap();
        let asset_id = riffra_host::register(
            &db,
            riffra_core::AssetKind::Audio,
            "audio",
            audio.to_str().unwrap(),
            None,
        )
        .unwrap();
        let missing_asset_id = riffra_host::register(
            &db,
            riffra_core::AssetKind::Audio,
            "missing audio",
            missing_audio.to_str().unwrap(),
            None,
        )
        .unwrap();
        fs::remove_file(&missing_audio).unwrap();

        let mut session = CreativeSession::new(1);
        let mut track =
            Track::instrument("track:instrument".try_into().unwrap(), "Instrument".into());
        track.effects.push(
            riffra_core::EffectDevice::new(
                "device:plugin".try_into().unwrap(),
                "Plugin".into(),
                plugin.to_string_lossy().into_owned(),
            )
            .unwrap(),
        );
        track.instrument = Some(
            TrackInstrument::built_in(
                "instrument:builtin".try_into().unwrap(),
                "Built In".into(),
                "preset-1".into(),
                "{}".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        session
            .arrangement
            .audio_clips
            .push(riffra_core::AudioClip::full_source(
                "clip:audio".try_into().unwrap(),
                "Audio".into(),
                "track:audio".try_into().unwrap(),
                asset_id.clone(),
                riffra_core::TimelineTick(0),
                48_000,
                48_000,
            ));
        session
            .arrangement
            .audio_clips
            .push(riffra_core::AudioClip::full_source(
                "clip:missing-audio".try_into().unwrap(),
                "Missing audio".into(),
                "track:audio".try_into().unwrap(),
                missing_asset_id.clone(),
                riffra_core::TimelineTick(0),
                48_000,
                48_000,
            ));

        let catalog = test_catalog(&root.0, &preset_root);
        let resources = resolve(&db, &catalog, &session).unwrap();

        assert_eq!(resources.audio_paths.get(&asset_id), Some(&audio));
        assert!(!resources.audio_paths.contains_key(&missing_asset_id));
        assert!(
            resources
                .existing_plugin_paths
                .contains(&plugin.to_string_lossy().into_owned())
        );
        assert_eq!(
            resources.built_in_base_dirs.get("preset-1"),
            Some(&preset_root)
        );
        fs::create_dir_all(root.0.join("plugins")).unwrap();
        fs::write(root.0.join("plugins/catalog.json"), b"not a catalog").unwrap();
        let Err(error) = resolve(&db, &catalog, &session) else {
            panic!("a broken plugin catalog must fail the resolution");
        };
        assert!(error.contains("plugin catalog could not be read"));
        drop(db);
        fs::remove_dir_all(root.0.join("library")).unwrap();
        fs::write(root.0.join("library"), b"not a directory").unwrap();
        assert!(riffra_host::LibraryDb::open(&root.0).is_err());
    }

    fn test_catalog(root: &Path, preset_root: &Path) -> BuiltInInstrumentCatalog {
        let manifest = serde_json::json!({
            "sourceRelease": "test",
            "presets": [{
                "id": "preset-1", "name": "Built In", "author": "Riffra",
                "category": "Test", "tags": ["test"],
                "recommendedRange": {"minMidi": 36, "maxMidi": 84},
                "preview": {"tempoBpm": 120.0, "ticksPerBeat": 480,
                    "timeSignature": {"numerator": 4, "denominator": 4},
                    "lengthTicks": 1920,
                    "notes": [{"tick": 0, "durationTicks": 480, "note": 60, "velocity": 100}]},
                "definitionPath": "definition.json", "resourceBasePath": "preset"
            }]
        });
        fs::write(root.join("manifest.json"), manifest.to_string()).unwrap();
        fs::write(root.join("definition.json"), "{}").unwrap();
        assert!(preset_root.is_dir());
        BuiltInInstrumentCatalog::load(root).unwrap()
    }
}
