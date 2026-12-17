use riffra_api::output::MissingDependency;
use riffra_core::{CreativeSession, Vst3Plugin};
use riffra_host::LibraryDb;
use std::path::Path;

fn collect_missing_plugin(
    missing: &mut Vec<MissingDependency>,
    (id, name): (&str, &str),
    plugin: &Vst3Plugin,
    used_by: String,
) {
    if plugin.disabled_placeholder || Path::new(&plugin.path).exists() {
        return;
    }
    missing.push(MissingDependency {
        kind: "plugin".into(),
        id: id.to_owned(),
        name: name.to_owned(),
        path: plugin.path.clone(),
        asset_id: None,
        used_by: vec![used_by],
    });
}

/// Collects every referenced audio asset or plugin binary whose content is not
/// present on disk. The session is still safe to open; this list is surfaced so
/// the user can relink, replace, ignore, or keep the reference as a disabled
/// placeholder.
///
/// # Errors
/// Returns an error when an asset location cannot be read from the database.
pub fn collect_missing(
    db: &LibraryDb,
    session: &CreativeSession,
) -> Result<Vec<MissingDependency>, String> {
    let mut missing = Vec::new();

    for clip in &session.arrangement.audio_clips {
        let Some(location) = riffra_host::resolve_content_location(db, &clip.asset_id)? else {
            // An unresolvable asset id is itself a missing dependency.
            missing.push(MissingDependency {
                kind: "file".into(),
                id: clip.id.to_string(),
                name: clip.name.clone(),
                path: clip.asset_id.to_string(),
                asset_id: Some(clip.asset_id.clone()),
                used_by: vec![format!("timeline:{}", clip.id)],
            });
            continue;
        };
        if !Path::new(&location).is_file() {
            missing.push(MissingDependency {
                kind: "file".into(),
                id: clip.id.to_string(),
                name: clip.name.clone(),
                path: location,
                asset_id: Some(clip.asset_id.clone()),
                used_by: vec![format!("timeline:{}", clip.id)],
            });
        }
    }

    for track in &session.arrangement.tracks {
        if let Some(instrument) = &track.instrument
            && let Some(plugin) = instrument.as_vst3()
        {
            collect_missing_plugin(
                &mut missing,
                (instrument.id.as_str(), instrument.name.as_str()),
                plugin,
                format!("track:{}:instrument", track.id),
            );
        }
        for device in &track.effects {
            let Some(plugin) = device.as_vst3() else {
                continue;
            };
            collect_missing_plugin(
                &mut missing,
                (device.id.as_str(), device.name.as_str()),
                plugin,
                format!("track:{}:effect:{}", track.id, device.id),
            );
        }
    }

    for (owner, effects) in session
        .arrangement
        .mixer
        .buses
        .iter()
        .map(|bus| (format!("bus:{}", bus.id), bus.effects.as_slice()))
        .chain(std::iter::once((
            "master".into(),
            session.arrangement.mixer.master_effects.as_slice(),
        )))
    {
        for device in effects {
            let Some(plugin) = device.as_vst3() else {
                continue;
            };
            collect_missing_plugin(
                &mut missing,
                (device.id.as_str(), device.name.as_str()),
                plugin,
                format!("{owner}:effect:{}", device.id),
            );
        }
    }

    Ok(missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::new_instance_id;
    use riffra_core::now_ms;
    use riffra_core::{AssetId, AudioClip, CreativeSession, EffectDevice, TimelineTick, Track};

    fn root() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "riffra-missing-{}-{}",
            std::process::id(),
            new_instance_id()
        ))
    }

    fn session_with_missing_asset(data_root: &Path) -> (CreativeSession, AssetId) {
        let asset_id = riffra_core::mint_asset_id();
        let mut session = CreativeSession::new(now_ms());
        let mut track = Track::audio("main".try_into().unwrap(), "Main".into());
        track.effects.push(
            EffectDevice::new(
                "plugin:gone".try_into().unwrap(),
                "Lost".into(),
                "C:\\gone\\Lost.vst3".into(),
            )
            .unwrap(),
        );
        session.arrangement.tracks.push(track);
        session.arrangement.audio_clips.push(AudioClip::full_source(
            "clip:missing".try_into().unwrap(),
            "lost".into(),
            "main".try_into().unwrap(),
            asset_id.clone(),
            TimelineTick(0),
            48_000,
            48_000,
        ));
        let _ = data_root;
        (session, asset_id)
    }

    #[test]
    fn collects_missing_assets_and_plugins_without_rejecting_session() {
        let data_root = root();
        let (session, _) = session_with_missing_asset(&data_root);
        let missing = collect_missing(&LibraryDb::open(&data_root).unwrap(), &session).unwrap();
        assert_eq!(missing.len(), 2);
        assert!(
            missing
                .iter()
                .any(|item| item.kind == "file" && item.asset_id.is_some())
        );
        assert!(missing.iter().any(|item| item.kind == "plugin"));
        std::fs::remove_dir_all(data_root.join("library")).unwrap();
        std::fs::create_dir_all(data_root.join("library/riffra.db")).unwrap();
        assert!(LibraryDb::open(&data_root).is_err());
        assert!(session.validate_and_normalize().is_ok());
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn existing_vst3_bundle_directory_is_not_reported_as_missing() {
        let data_root = root();
        let bundle = data_root.join("Present.vst3");
        std::fs::create_dir_all(&bundle).unwrap();
        let (mut session, _) = session_with_missing_asset(&data_root);
        session.arrangement.tracks[0]
            .effects
            .iter_mut()
            .find(|device| device.id.as_str() == "plugin:gone")
            .unwrap()
            .as_vst3_mut()
            .unwrap()
            .path = bundle.to_string_lossy().into_owned();
        let missing = collect_missing(&LibraryDb::open(&data_root).unwrap(), &session).unwrap();
        assert!(missing.iter().all(|item| item.kind != "plugin"));
        let _ = std::fs::remove_dir_all(data_root);
    }

    #[test]
    fn channel_devices_remain_in_place_as_actionable_placeholders() {
        let data_root = root();
        let mut session = CreativeSession::new(now_ms());
        let mut track = Track::instrument("synth".try_into().unwrap(), "Synth".into());
        let missing_device = |id: &str, name: &str| {
            EffectDevice::new(
                id.try_into().unwrap(),
                name.into(),
                format!("C:\\gone\\{name}.vst3"),
            )
            .unwrap()
        };
        track.instrument = Some(
            riffra_core::TrackInstrument::vst3(
                "instrument:gone".try_into().unwrap(),
                "Lost Synth".into(),
                r"C:\gone\Lost Synth.vst3".into(),
            )
            .unwrap(),
        );
        track.effects.push(missing_device("effect:gone", "Lost FX"));
        session.arrangement.tracks.push(track);
        session.arrangement.mixer.buses.push(riffra_core::MixBus {
            id: "bus:group".into(),
            name: "Group".into(),
            kind: riffra_core::MixBusKind::Group,
            gain_db: 0.0,
            pan: 0.0,
            pan_law: riffra_core::PanLaw::default(),
            effects: vec![missing_device("effect:bus", "Bus FX")],
        });
        session
            .arrangement
            .mixer
            .master_effects
            .push(missing_device("effect:master", "Master FX"));

        let missing = collect_missing(&LibraryDb::open(&data_root).unwrap(), &session).unwrap();
        assert_eq!(missing.len(), 4);
        assert!(
            missing
                .iter()
                .any(|item| item.used_by == ["track:synth:instrument"])
        );
        assert!(
            missing
                .iter()
                .any(|item| item.used_by == ["track:synth:effect:effect:gone"])
        );

        assert!(
            missing
                .iter()
                .any(|item| item.used_by == ["bus:bus:group:effect:effect:bus"])
        );
        assert!(
            missing
                .iter()
                .any(|item| item.used_by == ["master:effect:effect:master"])
        );
        assert!(session.validate_and_normalize().is_ok());
    }
}
