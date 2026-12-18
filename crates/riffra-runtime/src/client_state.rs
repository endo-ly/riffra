//! Client projections of canonical state without VST3 state bodies.

use riffra_api::output::{ClientCanonicalState, RigState, SessionView};
use riffra_core::{
    CanonicalState, CreativeSession, DeviceId, EffectDevice, EffectDeviceSource, Rig, Vst3Plugin,
};
use riffra_host::PluginStateHasher;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Projects a canonical state for clients, replacing VST3 state bodies with
/// short hashes keyed by device id.
pub(crate) fn canonical_state(
    canonical: &CanonicalState,
    hasher: &PluginStateHasher,
) -> ClientCanonicalState {
    let (session, plugin_state_hashes) = strip_session(&canonical.session, hasher);
    ClientCanonicalState {
        project_id: canonical.project_id.clone(),
        session,
        work: canonical.work.clone(),
        sequence: canonical.sequence,
        history: canonical.history.clone(),
        plugin_state_hashes,
    }
}

/// Projects the song and work state for `session.get`.
pub(crate) fn session_view(canonical: &CanonicalState, hasher: &PluginStateHasher) -> SessionView {
    let (session, plugin_state_hashes) = strip_session(&canonical.session, hasher);
    SessionView {
        session,
        work: canonical.work.clone(),
        plugin_state_hashes,
    }
}

/// Returns the short VST3 state hash of every device in `session` that holds one.
pub(crate) fn plugin_state_hashes(
    session: &CreativeSession,
    hasher: &PluginStateHasher,
) -> BTreeMap<DeviceId, String> {
    let mut hashes = BTreeMap::new();
    session.for_each_vst3_device(|device_id, plugin| {
        if let Some(state) = &plugin.state_data {
            hashes.insert(device_id.clone(), short_hash(hasher, state));
        }
    });
    hashes
}

/// Strips VST3 state bodies from a rig list delivered to clients.
pub(crate) fn rig_state(
    mut rigs: Vec<Rig>,
    active_rig_id: Option<String>,
    last_played_rig_id: Option<String>,
) -> RigState {
    for rig in &mut rigs {
        for device in &mut rig.effects {
            let EffectDevice { source, .. } = device;
            if let EffectDeviceSource::Vst3(plugin) = source {
                plugin.state_data = None;
            }
        }
    }
    RigState {
        rigs,
        active_rig_id,
        last_played_rig_id,
    }
}

/// Returns the short content hash of one raw VST3 state body.
pub(crate) fn state_body_hash(hasher: &PluginStateHasher, state: &str) -> String {
    let state: Arc<str> = Arc::from(state);
    short_hash(hasher, &state)
}

fn strip_session(
    session: &CreativeSession,
    hasher: &PluginStateHasher,
) -> (CreativeSession, BTreeMap<DeviceId, String>) {
    let mut stripped = session.clone();
    let mut hashes = BTreeMap::new();
    stripped.for_each_vst3_device_mut(|device_id, plugin| {
        take_hash(device_id, plugin, hasher, &mut hashes);
    });
    (stripped, hashes)
}

fn take_hash(
    device_id: &DeviceId,
    plugin: &mut Vst3Plugin,
    hasher: &PluginStateHasher,
    hashes: &mut BTreeMap<DeviceId, String>,
) {
    if let Some(state) = plugin.state_data.take() {
        hashes.insert(device_id.clone(), short_hash(hasher, &state));
    }
}

fn short_hash(hasher: &PluginStateHasher, state: &Arc<str>) -> String {
    hasher
        .hash(state)
        .expect("plugin state hash cache was poisoned")
}
