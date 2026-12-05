//! Crash evidence and recovery policy for the isolated audio sidecar.
//!
//! The native sidecar writes a breadcrumb before it loads plugin state or
//! enters plugin processing. When the process stops unexpectedly, the Host
//! reads that breadcrumb, quarantines the offending plugin for the rest of the
//! Runtime session, and pauses automatic restarts after repeated crashes.

use super::AudioSupervisor;
use crate::api::output::RuntimeLoadStep;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Unexpected sidecar exits counted by the restart circuit breaker.
pub(crate) const SIDECAR_CRASH_LIMIT: usize = 3;
/// Sliding window in which those exits must happen to pause automatic restarts.
pub(crate) const SIDECAR_CRASH_WINDOW: Duration = Duration::from_secs(60);

/// Resolves the breadcrumb path shared between the Host and its audio sidecar.
pub(crate) fn crash_breadcrumb_path(data_root: &Path) -> PathBuf {
    data_root
        .join("control")
        .join("audio-crash-breadcrumb.json")
}

/// One plugin boundary the native engine records before it can crash.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CrashBreadcrumb {
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) device_id: Option<String>,
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) plugin_path: Option<String>,
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) plugin_name: Option<String>,
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) stage: Option<String>,
}

impl CrashBreadcrumb {
    /// Parses a breadcrumb, ignoring padding and empty output.
    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let text =
            text.trim_matches(|character: char| character == '\0' || character.is_whitespace());
        if text.is_empty() {
            return None;
        }
        serde_json::from_str::<Self>(text)
            .ok()
            .filter(|breadcrumb| breadcrumb.plugin_path.is_some() || breadcrumb.device_id.is_some())
    }

    fn into_plugin(self) -> Option<QuarantinedPlugin> {
        let plugin_path = self.plugin_path?;
        Some(QuarantinedPlugin {
            plugin_path,
            plugin_name: self.plugin_name,
            device_id: self.device_id,
            stage: self.stage,
        })
    }
}

fn optional_text<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(value
        .map(|value| {
            value
                .trim_matches(|character: char| character == '\0' || character.is_whitespace())
                .to_owned()
        })
        .filter(|value| !value.is_empty()))
}

/// A plugin the Runtime keeps out of execution after it crashed the engine.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct QuarantinedPlugin {
    pub(crate) plugin_path: String,
    pub(crate) plugin_name: Option<String>,
    pub(crate) device_id: Option<String>,
    pub(crate) stage: Option<String>,
}

impl QuarantinedPlugin {
    pub(crate) fn label(&self) -> String {
        self.plugin_name.clone().unwrap_or_else(|| {
            Path::new(&self.plugin_path)
                .file_stem()
                .and_then(|name| name.to_str())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&self.plugin_path)
                .to_owned()
        })
    }
}

/// Runtime-only set of plugins that must stay out of live projections.
#[derive(Clone, Debug, Default)]
pub(crate) struct RuntimeQuarantine {
    plugins: Vec<QuarantinedPlugin>,
}

impl RuntimeQuarantine {
    /// Adds a plugin once. Returns whether the plugin is newly quarantined.
    pub(crate) fn quarantine(&mut self, plugin: QuarantinedPlugin) -> bool {
        if self.contains(&plugin.plugin_path) {
            return false;
        }
        self.plugins.push(plugin);
        true
    }

    pub(crate) fn contains(&self, plugin_path: &str) -> bool {
        self.plugins.iter().any(|plugin| {
            crate::plugins::catalog::same_plugin_path(&plugin.plugin_path, plugin_path)
        })
    }

    pub(crate) fn plugin_paths(&self) -> Vec<String> {
        self.plugins
            .iter()
            .map(|plugin| plugin.plugin_path.clone())
            .collect()
    }
}

/// Counts unexpected exits and pauses automatic restarts after a crash loop.
#[derive(Debug, Default)]
pub(crate) struct SidecarRestartBreaker {
    crashes: Vec<Instant>,
}

impl SidecarRestartBreaker {
    /// Records an unexpected exit and reports whether automatic restarts must stop.
    pub(crate) fn record_unexpected_exit(&mut self, now: Instant) -> bool {
        self.crashes
            .retain(|crash| now.duration_since(*crash) <= SIDECAR_CRASH_WINDOW);
        self.crashes.push(now);
        self.crashes.len() >= SIDECAR_CRASH_LIMIT
    }

    pub(crate) fn reset(&mut self) {
        self.crashes.clear();
    }
}

impl AudioSupervisor {
    /// Reads the crash breadcrumb and any in-flight device load to name the
    /// plugin that most likely stopped the sidecar.
    pub(super) fn crash_offender(&self) -> Option<QuarantinedPlugin> {
        if let Some(breadcrumb) = self
            .crash_breadcrumb_path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| CrashBreadcrumb::parse(&bytes))
            .and_then(CrashBreadcrumb::into_plugin)
        {
            return Some(breadcrumb);
        }
        super::command_bus::in_flight_load_progress(&self.command_bus.pending)
            .and_then(offender_from_load_progress)
    }

    /// Adds a plugin to the runtime-only quarantine. Returns whether it is new.
    pub(super) fn quarantine_plugin(&self, plugin: QuarantinedPlugin) -> bool {
        self.quarantine
            .lock()
            .map(|mut quarantine| quarantine.quarantine(plugin))
            .unwrap_or(false)
    }

    /// Plugin paths excluded from every live execution projection.
    pub(crate) fn quarantined_plugin_paths(&self) -> Vec<String> {
        self.quarantine
            .lock()
            .map(|quarantine| quarantine.plugin_paths())
            .unwrap_or_default()
    }

    /// Restarts that were paused after repeated crashes are allowed again.
    pub(crate) fn reset_sidecar_restart_breaker(&self) {
        if let Ok(mut breaker) = self.restart_breaker.lock() {
            breaker.reset();
        }
    }

    /// Removes a breadcrumb left by an earlier crash before a clean start.
    pub(super) fn clear_crash_breadcrumb(&self) {
        let Some(path) = self.crash_breadcrumb_path.as_deref() else {
            return;
        };
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            tracing::warn!(path = %path.display(), %error, "audio crash breadcrumb directory could not be prepared");
        }
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "stale audio crash breadcrumb could not be removed");
            }
        }
    }
}

/// Names the plugin a load was working on when the sidecar stopped.
fn offender_from_load_progress(progress: RuntimeLoadStep) -> Option<QuarantinedPlugin> {
    if progress.plugin_path.is_empty() {
        return None;
    }
    Some(QuarantinedPlugin {
        plugin_path: progress.plugin_path,
        plugin_name: None,
        device_id: (!progress.device_id.is_empty()).then_some(progress.device_id),
        stage: Some("load".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn breadcrumb(text: &str) -> Option<QuarantinedPlugin> {
        CrashBreadcrumb::parse(text.as_bytes()).and_then(CrashBreadcrumb::into_plugin)
    }

    #[test]
    fn reads_the_offending_plugin_from_a_padded_breadcrumb() {
        let crumb = breadcrumb(
            "{\"deviceId\":\"device:1\",\"pluginPath\":\"C:/plugins/Crash.vst3\",\
             \"pluginName\":\"Crash\",\"stage\":\"process\"}\0\0\0",
        )
        .expect("a breadcrumb naming a plugin must parse");

        assert_eq!(crumb.plugin_path, "C:/plugins/Crash.vst3");
        assert_eq!(crumb.device_id.as_deref(), Some("device:1"));
        assert_eq!(crumb.plugin_name.as_deref(), Some("Crash"));
        assert_eq!(crumb.stage.as_deref(), Some("process"));
    }

    #[test]
    fn ignores_an_empty_or_incomplete_breadcrumb() {
        assert!(CrashBreadcrumb::parse(b"\0\0 ").is_none());
        assert!(CrashBreadcrumb::parse(b"not json").is_none());
        assert!(CrashBreadcrumb::parse(br#"{"stage":"load"}"#).is_none());
    }

    #[test]
    fn falls_back_to_the_device_that_was_loading() {
        let progress = RuntimeLoadStep {
            phase: crate::api::output::RuntimeLoadPhase::Restoring,
            owner_id: "track:1".into(),
            device_id: "device:1".into(),
            plugin_path: "C:/plugins/Loading.vst3".into(),
            completed_devices: 0,
            total_devices: 2,
        };

        let offender = offender_from_load_progress(progress).expect("a load must name its plugin");
        assert_eq!(offender.plugin_path, "C:/plugins/Loading.vst3");
        assert_eq!(offender.device_id.as_deref(), Some("device:1"));
        assert_eq!(offender.stage.as_deref(), Some("load"));
    }

    #[test]
    fn quarantine_records_each_plugin_once() {
        let mut quarantine = RuntimeQuarantine::default();
        let plugin = QuarantinedPlugin {
            plugin_path: "C:/plugins/Crash.vst3".into(),
            plugin_name: Some("Crash".into()),
            device_id: Some("device:1".into()),
            stage: Some("load".into()),
        };

        assert!(quarantine.quarantine(plugin.clone()));
        assert!(!quarantine.quarantine(plugin));
        assert!(quarantine.contains("C:/plugins/Crash.vst3"));
        assert_eq!(quarantine.plugin_paths(), ["C:/plugins/Crash.vst3"]);
    }

    #[test]
    fn repeated_exits_inside_the_window_pause_automatic_restarts() {
        let now = Instant::now();
        let mut breaker = SidecarRestartBreaker::default();

        assert!(!breaker.record_unexpected_exit(now));
        assert!(!breaker.record_unexpected_exit(now + Duration::from_secs(10)));
        assert!(breaker.record_unexpected_exit(now + Duration::from_secs(20)));
    }

    #[test]
    fn exits_spread_beyond_the_window_do_not_trip_the_breaker() {
        let now = Instant::now();
        let mut breaker = SidecarRestartBreaker::default();

        assert!(!breaker.record_unexpected_exit(now));
        assert!(!breaker.record_unexpected_exit(now + Duration::from_secs(61)));
        assert!(!breaker.record_unexpected_exit(now + Duration::from_secs(122)));
    }

    #[test]
    fn explicit_recovery_allows_restarts_again() {
        let now = Instant::now();
        let mut breaker = SidecarRestartBreaker::default();
        for second in 0..SIDECAR_CRASH_LIMIT - 1 {
            assert!(!breaker.record_unexpected_exit(now + Duration::from_secs(second as u64)));
        }
        assert!(breaker.record_unexpected_exit(now + Duration::from_secs(30)));

        breaker.reset();

        assert!(!breaker.record_unexpected_exit(now + Duration::from_secs(40)));
    }
}
