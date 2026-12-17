pub use crate::scan_protocol::{
    PluginParameterDescription as ParameterInfo,
    PluginParameterDisplayConversion as DisplayConversion,
};
use crate::scan_protocol::{PluginScanMessage, PluginScanMetadata};
use riffra_api::output::{
    DeviceSidechainCapability, PluginRole, PluginScanState, ScanIssue, ScanReport,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const SCANNER_TIMEOUT: Duration = Duration::from_secs(30);

/// Probes a plugin's Mono and Stereo auxiliary layouts in the isolated scanner.
pub fn probe_sidechain_capability(
    scanner: &Path,
    plugin_path: &Path,
) -> Result<DeviceSidechainCapability, String> {
    let expected_path = plugin_path
        .to_str()
        .ok_or_else(|| "VST3 path is not valid UTF-8".to_string())?;
    let stdout = run_scanner(
        scanner,
        &[OsStr::new("--probe-sidechain"), plugin_path.as_os_str()],
        "sidechain capability probe",
    )?;
    let message: PluginScanMessage = serde_json::from_slice(&stdout)
        .map_err(|error| format!("invalid capability result: {error}"))?;
    let PluginScanMessage::SidechainCapability { path, sidechain } = message else {
        return Err("isolated scanner returned a mismatched sidechain capability".into());
    };
    if path != expected_path {
        return Err("isolated scanner returned a mismatched sidechain capability".into());
    }
    Ok(DeviceSidechainCapability {
        available: sidechain.available,
        mono: sidechain.mono,
        stereo: sidechain.stereo,
        channels: sidechain.channels,
        reason: sidechain.reason,
    })
}

fn spawn_scanner(scanner: &Path, args: &[&OsStr]) -> Result<Child, String> {
    let mut command = Command::new(scanner);
    command
        .args(args)
        .arg("--parent-pid")
        .arg(std::process::id().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    riffra_host::spawn_managed_sidecar(command)
        .map_err(|error| format!("isolated scanner could not start: {error}"))
}

fn run_scanner(scanner: &Path, args: &[&OsStr], operation: &str) -> Result<Vec<u8>, String> {
    let mut child = spawn_scanner(scanner, args)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "isolated scanner stdout is unavailable".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "isolated scanner stderr is unavailable".to_string())?;
    let stdout_reader = thread::spawn(move || read_to_end(stdout));
    let stderr_reader = thread::spawn(move || read_to_end(stderr));
    let deadline = Instant::now() + SCANNER_TIMEOUT;
    let mut timed_out = false;
    let status = loop {
        match child
            .try_wait()
            .map_err(|error| format!("isolated scanner status could not be read: {error}"))?
        {
            Some(status) => break status,
            None if Instant::now() >= deadline => {
                timed_out = true;
                let _ = child.kill();
                break child
                    .wait()
                    .map_err(|error| format!("isolated scanner could not be stopped: {error}"))?;
            }
            None => thread::sleep(Duration::from_millis(25)),
        }
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| "isolated scanner stdout reader panicked".to_string())??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| "isolated scanner stderr reader panicked".to_string())??;
    if timed_out {
        return Err(format!(
            "{operation} exceeded {} seconds",
            SCANNER_TIMEOUT.as_secs()
        ));
    }
    if !status.success() {
        if let Ok(PluginScanMessage::Error { message, .. }) =
            serde_json::from_slice::<PluginScanMessage>(&stdout)
        {
            return Err(message);
        }
        return Err(format!(
            "{operation} failed; stdout: {}; stderr: {}",
            excerpt(&stdout),
            excerpt(&stderr)
        ));
    }
    Ok(stdout)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayRequest {
    pub name: String,
    pub index: Option<u32>,
    pub display: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParameterDescription {
    pub parameters: Vec<ParameterInfo>,
    pub parameter_values: Vec<f32>,
    /// Plugin state after the requested values were applied and processed.
    #[serde(default)]
    pub state_data: Option<String>,
    pub conversions: Vec<Vec<DisplayConversion>>,
}

struct TemporaryRequest(std::path::PathBuf);

impl Drop for TemporaryRequest {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub fn describe_parameters(
    scanner: &Path,
    plugin: &riffra_core::Vst3Plugin,
    displays: &[DisplayRequest],
) -> Result<ParameterDescription, String> {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!(
        "riffra-parameter-request-{}.json",
        uuid::Uuid::now_v7()
    ));
    let guard = TemporaryRequest(path);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&guard.0)
        .map_err(|error| format!("parameter request could not be created: {error}"))?;
    serde_json::to_writer(
        &mut file,
        &serde_json::json!({
            "stateData": plugin.state_data,
            "parameterValues": plugin.parameter_values,
            "displayRequests": displays,
        }),
    )
    .map_err(|error| format!("parameter request could not be encoded: {error}"))?;
    file.flush()
        .map_err(|error| format!("parameter request could not be written: {error}"))?;
    drop(file);
    let output = run_scanner(
        scanner,
        &[
            OsStr::new("--describe-parameters"),
            OsStr::new(&plugin.path),
            guard.0.as_os_str(),
        ],
        "parameter probe",
    )?;
    let message: PluginScanMessage = serde_json::from_slice(&output)
        .map_err(|error| format!("invalid parameter probe result: {error}"))?;
    let PluginScanMessage::Parameters {
        path,
        parameters,
        parameter_values,
        state_data,
        conversions,
    } = message
    else {
        return Err("isolated scanner returned a mismatched parameter result".into());
    };
    if path != plugin.path || conversions.len() != displays.len() {
        return Err("isolated scanner returned a mismatched parameter result".into());
    }
    let description = ParameterDescription {
        parameters,
        parameter_values,
        state_data,
        conversions,
    };
    let mut indices = std::collections::BTreeSet::new();
    if description
        .parameter_values
        .iter()
        .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
    {
        return Err("isolated scanner returned invalid parameter values".into());
    }
    for parameter in &description.parameters {
        if !indices.insert(parameter.index)
            || usize::try_from(parameter.index)
                .ok()
                .is_none_or(|index| index >= description.parameter_values.len())
            || !parameter.default_value.is_finite()
            || !(0.0..=1.0).contains(&parameter.default_value)
            || parameter
                .choices
                .iter()
                .any(|choice| !choice.value.is_finite() || !(0.0..=1.0).contains(&choice.value))
        {
            return Err("isolated scanner returned invalid parameter metadata".into());
        }
    }
    for conversion in description.conversions.iter().flatten() {
        if !indices.contains(&conversion.index)
            || conversion
                .value
                .is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value))
            || conversion.value.is_some() == conversion.error.is_some()
        {
            return Err("isolated scanner returned invalid display conversion".into());
        }
    }
    Ok(description)
}

#[derive(Debug)]
enum ValidationOutcome {
    Validated(Box<PluginScanMetadata>),
    Failed(String),
    Quarantined(String),
}

/// Validates every discovered plugin through the isolated scanner process.
pub fn validate_report(report: ScanReport, scanner: &Path) -> Result<ScanReport, String> {
    validate_report_with_cancel(report, scanner, None, |_, _| {})
}

/// Validates discovered plugins while honoring a caller-owned cancellation flag.
pub fn validate_report_with_cancel(
    mut report: ScanReport,
    scanner: &Path,
    cancelled: Option<Arc<AtomicBool>>,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<ScanReport, String> {
    let candidates = report
        .plugins
        .iter()
        .filter(|plugin| plugin.scan_state == PluginScanState::Discovered)
        .map(|plugin| plugin.path.clone())
        .collect::<Vec<_>>();
    let total = candidates.len();
    let worker_count = std::thread::available_parallelism()
        .map_or(2, |parallelism| (parallelism.get() / 2).clamp(1, 4))
        .min(total);
    if worker_count == 0 {
        return Ok(report);
    }

    let stop = AtomicBool::new(false);
    let next = AtomicUsize::new(0);
    let mut outcomes = (0..total).map(|_| None).collect::<Vec<_>>();
    let mut first_error: Option<String> = None;
    std::thread::scope(|scope| {
        let (sender, receiver) = std::sync::mpsc::channel();
        for _ in 0..worker_count {
            let sender = sender.clone();
            let candidates = &candidates;
            let stop = &stop;
            let cancelled = cancelled.as_deref();
            let next = &next;
            scope.spawn(move || {
                loop {
                    if stop.load(Ordering::Acquire)
                        || cancelled.is_some_and(|flag| flag.load(Ordering::Acquire))
                    {
                        break;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = candidates.get(index) else {
                        break;
                    };
                    let outcome = validate_one(scanner, path, || {
                        stop.load(Ordering::Acquire)
                            || cancelled.is_some_and(|flag| flag.load(Ordering::Acquire))
                    });
                    let failed = outcome.is_err();
                    if sender.send((index, outcome)).is_err() {
                        break;
                    }
                    if failed {
                        stop.store(true, Ordering::Release);
                    }
                }
            });
        }
        drop(sender);
        let mut completed = 0usize;
        for (index, outcome) in receiver {
            match outcome {
                Ok(outcome) => {
                    outcomes[index] = Some(outcome);
                    completed += 1;
                    on_progress(completed, total);
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
    });
    if let Some(error) = first_error {
        return Err(error);
    }

    for (index, outcome) in outcomes.into_iter().enumerate() {
        let Some(outcome) = outcome else {
            return Err(
                "VST3 validation cancelled; the previous catalog remains unchanged.".into(),
            );
        };
        let path = &candidates[index];
        let Some(plugin) = report
            .plugins
            .iter_mut()
            .find(|plugin| plugin.path == *path)
        else {
            continue;
        };
        match outcome {
            ValidationOutcome::Validated(metadata) => {
                plugin.name = metadata.name;
                plugin.vendor = (!metadata.vendor.trim().is_empty()).then_some(metadata.vendor);
                plugin.version = (!metadata.version.trim().is_empty()).then_some(metadata.version);
                plugin.identifier = Some(metadata.identifier);
                plugin.role = Some(if metadata.is_instrument {
                    PluginRole::Instrument
                } else {
                    PluginRole::Effect
                });
                plugin.scan_state = PluginScanState::Validated;
            }
            ValidationOutcome::Failed(message) => {
                plugin.scan_state = PluginScanState::Failed;
                report.issues.push(ScanIssue {
                    path: path.clone(),
                    message,
                });
            }
            ValidationOutcome::Quarantined(message) => {
                plugin.scan_state = PluginScanState::Quarantined;
                report.issues.push(ScanIssue {
                    path: path.clone(),
                    message,
                });
            }
        }
    }
    Ok(report)
}

fn validate_one(
    scanner: &Path,
    path: &str,
    cancelled: impl Fn() -> bool,
) -> Result<ValidationOutcome, String> {
    let mut child = spawn_scanner(scanner, &[OsStr::new("--scan"), OsStr::new(path)])?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "isolated scanner stdout is unavailable".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "isolated scanner stderr is unavailable".to_string())?;
    let stdout_reader = thread::spawn(move || read_to_end(stdout));
    let stderr_reader = thread::spawn(move || read_to_end(stderr));
    let deadline = Instant::now() + SCANNER_TIMEOUT;
    let status = loop {
        if cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(
                "VST3 validation cancelled; the previous catalog remains unchanged.".into(),
            );
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(ValidationOutcome::Quarantined(format!(
                "Plugin scan exceeded {} seconds and was terminated. The plugin is quarantined; session data is safe.",
                SCANNER_TIMEOUT.as_secs()
            )));
        }
        match child
            .try_wait()
            .map_err(|error| format!("isolated scanner status could not be read: {error}"))?
        {
            Some(status) => break status,
            None => thread::sleep(Duration::from_millis(25)),
        }
    };
    let stdout = stdout_reader
        .join()
        .map_err(|_| "isolated scanner stdout reader panicked".to_string())??;
    let stderr = stderr_reader
        .join()
        .map_err(|_| "isolated scanner stderr reader panicked".to_string())??;
    Ok(interpret_result(&stdout, &stderr, status.success()))
}

fn read_to_end<R: Read>(mut reader: R) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .map_err(|error| format!("scanner output could not be read: {error}"))?;
    Ok(bytes)
}

fn interpret_result(stdout: &[u8], stderr: &[u8], succeeded: bool) -> ValidationOutcome {
    let envelope = match serde_json::from_slice::<PluginScanMessage>(stdout) {
        Ok(envelope) => envelope,
        Err(error) => {
            return ValidationOutcome::Quarantined(scanner_failure(
                &format!("the scanner did not return one JSON envelope ({error})"),
                stdout,
                stderr,
            ));
        }
    };
    match envelope {
        PluginScanMessage::Result {
            plugins,
            load_tested,
            load_test_message,
            ..
        } if succeeded => {
            if let Some(plugin) = plugins.into_iter().next() {
                if !load_tested {
                    return ValidationOutcome::Quarantined(format!(
                        "VST3 load validation failed: {load_test_message} The plugin is quarantined to prevent the audio engine from freezing."
                    ));
                }
                return ValidationOutcome::Validated(Box::new(plugin));
            }
        }
        PluginScanMessage::Error { message, .. } => {
            return ValidationOutcome::Failed(message);
        }
        _ => {}
    }
    ValidationOutcome::Quarantined(scanner_failure(
        "the scanner did not return a usable scan result",
        stdout,
        stderr,
    ))
}

/// Builds the quarantine message for a scanner that returned no usable scan
/// result, with bounded views of both isolated streams.
fn scanner_failure(reason: &str, stdout: &[u8], stderr: &[u8]) -> String {
    let mut message = format!(
        "Plugin scanner exited unexpectedly. The candidate is quarantined; session data is safe. Diagnostic: {reason}"
    );
    for (label, bytes) in [("stdout", stdout), ("stderr", stderr)] {
        let excerpt = excerpt(bytes);
        if !excerpt.is_empty() {
            message.push_str(&format!(". {label}: {excerpt}"));
        }
    }
    message
}

/// Bounded single-line view of the tail of a scanner byte stream for error
/// messages.
fn excerpt(bytes: &[u8]) -> String {
    const LIMIT: usize = 240;
    let flattened = String::from_utf8_lossy(bytes)
        .chars()
        .map(|ch| match ch {
            '\r' | '\n' => ' ',
            other => other,
        })
        .collect::<String>();
    let trimmed = flattened.trim();
    let start = trimmed
        .char_indices()
        .rev()
        .nth(LIMIT - 1)
        .map_or(0, |(index, _)| index);
    trimmed[start..].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    fn fake_scanner(root: &Path) -> PathBuf {
        fs::write(
            root.join("pluginScan.result.json"),
            include_bytes!("../../../../contracts/sidecar/messages/pluginScan.result.json"),
        )
        .unwrap();
        #[cfg(unix)]
        let scanner = root.join("riffra-plugin-scan");
        #[cfg(windows)]
        let scanner = root.join("riffra-plugin-scan.cmd");
        #[cfg(unix)]
        let script = r#"#!/bin/sh
case "$2" in
  *crash*) exit 7 ;;
  *slow*) sleep 30 ;;
esac
cat "$(dirname "$0")/pluginScan.result.json"
"#;
        #[cfg(windows)]
        let script = "@echo off\r\necho %2 | findstr /C:\"crash\" >NUL\r\nif not errorlevel 1 exit /b 7\r\necho %2 | findstr /C:\"slow\" >NUL\r\nif not errorlevel 1 (\r\n  ping -n 30 127.0.0.1 >NUL\r\n  exit /b 0\r\n)\r\ntype \"%~dp0pluginScan.result.json\"\r\n";
        fs::write(&scanner, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&scanner).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&scanner, permissions).unwrap();
        }
        scanner
    }

    #[test]
    fn validates_candidates_in_parallel_and_quarantines_crashes() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-validation-{}",
            riffra_core::new_instance_id()
        ));
        let plugins_root = root.join("VST3");
        for name in ["alpha.vst3", "beta.vst3", "crash.vst3"] {
            fs::create_dir_all(plugins_root.join(name)).unwrap();
        }
        let scanner = fake_scanner(&root);
        let report = crate::plugins::discover(&root);
        let expected_paths = report
            .plugins
            .iter()
            .map(|plugin| plugin.path.clone())
            .collect::<Vec<_>>();
        let mut progress = Vec::new();

        // Act
        let validated = validate_report_with_cancel(report, &scanner, None, |completed, total| {
            progress.push((completed, total));
        })
        .unwrap();

        // Assert
        assert_eq!(
            validated
                .plugins
                .iter()
                .map(|plugin| plugin.path.clone())
                .collect::<Vec<_>>(),
            expected_paths
        );
        assert_eq!(
            validated
                .plugins
                .iter()
                .map(|plugin| plugin.scan_state)
                .collect::<Vec<_>>(),
            [
                PluginScanState::Validated,
                PluginScanState::Validated,
                PluginScanState::Quarantined,
            ]
        );
        assert_eq!(validated.issues.len(), 1);
        assert_eq!(validated.issues[0].path, expected_paths[2]);
        assert_eq!(
            progress
                .iter()
                .map(|(completed, _)| *completed)
                .collect::<Vec<_>>(),
            [1, 2, 3]
        );
        assert!(progress.iter().all(|(_, total)| *total == 3));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cancellation_stops_parallel_plugin_validation() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-plugin-validation-cancel-{}",
            riffra_core::new_instance_id()
        ));
        let plugins_root = root.join("VST3");
        for name in ["slow-a.vst3", "slow-b.vst3"] {
            fs::create_dir_all(plugins_root.join(name)).unwrap();
        }
        let scanner = fake_scanner(&root);
        let report = crate::plugins::discover(&root);
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let started = Instant::now();
        let (sender, receiver) = std::sync::mpsc::channel();
        let handle = thread::spawn(move || {
            let result = validate_report_with_cancel(report, &scanner, Some(flag), |_, _| {});
            sender.send(result).unwrap();
        });
        thread::sleep(Duration::from_millis(200));

        // Act
        cancelled.store(true, Ordering::Release);
        let result = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("validation should stop promptly after cancellation");
        handle.join().unwrap();

        // Assert
        assert!(
            result
                .expect_err("cancelled validation must fail")
                .contains("VST3 validation cancelled")
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn interprets_successful_scanner_output() {
        let output =
            include_bytes!("../../../../contracts/sidecar/messages/pluginScan.result.json");
        assert!(matches!(
            interpret_result(output, b"", true),
            ValidationOutcome::Validated(_)
        ));
    }

    #[test]
    fn quarantines_a_plugin_that_cannot_be_loaded() {
        let output = std::str::from_utf8(include_bytes!(
            "../../../../contracts/sidecar/messages/pluginScan.result.json"
        ))
        .unwrap()
        .replace("\"loadTested\": true", "\"loadTested\": false");
        assert!(matches!(
            interpret_result(output.as_bytes(), b"", true),
            ValidationOutcome::Quarantined(_)
        ));
    }

    #[test]
    fn quarantines_scanner_output_contaminated_by_plugin_stdout() {
        // Arrange
        let output = format!(
            "{}\nriffra-test-plugin-stdout-crt",
            include_str!("../../../../contracts/sidecar/messages/pluginScan.result.json")
        );

        // Act
        let ValidationOutcome::Quarantined(message) =
            interpret_result(output.as_bytes(), b"", true)
        else {
            panic!("contaminated scanner output must be quarantined");
        };

        // Assert
        assert!(message.contains("riffra-test-plugin-stdout-crt"));
    }
}
