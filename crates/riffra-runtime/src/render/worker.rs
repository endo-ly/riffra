//! Process adapter for device-independent Riffra offline rendering.

use crate::render::{OfflineRenderRequest, OfflineRenderTarget};
use riffra_engine::audio::wire::{OfflineRenderEnvelope, RenderMessage, SIDECAR_PROTOCOL_VERSION};
use riffra_engine::execution::{
    OfflineCaptureOutput, OfflineRenderOutput, OfflineRenderRequest as OfflineRenderRequestSpec,
    OfflineStemOutput,
};
use std::{
    collections::VecDeque,
    io::{Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Output, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use thiserror::Error;

/// How often the parent re-checks a running worker for cancellation and exit.
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(25);
/// How long a cancelled worker may take to observe its closed request pipe before it is
/// killed. A worker inside third-party plugin code cannot observe the request at all, and
/// cancellation must still complete.
const CANCEL_GRACE: Duration = Duration::from_millis(500);
/// Largest standard output retained from one worker. A response is one JSON
/// message, so anything beyond this cannot be valid.
const MAX_STDOUT_BYTES: usize = 4 * 1024 * 1024;
/// Tail of standard error retained for diagnostics.
const MAX_STDERR_TAIL_BYTES: usize = 64 * 1024;

/// Kills and waits for the worker when the guard is dropped.
struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self(Some(child))
    }

    fn child(&mut self) -> Option<&mut Child> {
        self.0.as_mut()
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn read_stdout(mut stdout: impl Read) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = stdout.read(&mut buffer)?;
        if read == 0 {
            return Ok(bytes);
        }
        if bytes.len() < MAX_STDOUT_BYTES {
            let remaining = MAX_STDOUT_BYTES - bytes.len();
            bytes.extend_from_slice(&buffer[..read.min(remaining)]);
        }
    }
}

fn read_stderr_tail(mut stderr: impl Read) -> std::io::Result<Vec<u8>> {
    let mut tail = VecDeque::with_capacity(MAX_STDERR_TAIL_BYTES);
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let read = stderr.read(&mut buffer)?;
        if read == 0 {
            return Ok(tail.into());
        }
        for byte in &buffer[..read] {
            if tail.len() == MAX_STDERR_TAIL_BYTES {
                tail.pop_front();
            }
            tail.push_back(*byte);
        }
    }
}

/// Failure reported while invoking the offline render worker.
#[derive(Debug, Error)]
enum RenderWorkerError {
    #[error("render worker could not start: {0}")]
    Spawn(#[source] std::io::Error),
    #[error("render request could not be encoded: {0}")]
    Encode(#[source] serde_json::Error),
    #[error("render request could not be sent: {0}")]
    Write(#[source] std::io::Error),
    #[error("render worker could not be awaited: {0}")]
    Wait(#[source] std::io::Error),
    #[error(
        "render worker returned an invalid response: {error}; stdout: {stdout}; stderr: {stderr}"
    )]
    InvalidResponse {
        #[source]
        error: serde_json::Error,
        stdout: String,
        stderr: String,
    },
    #[error("render worker failed: {0}")]
    Rejected(String),
    #[error("render worker exited without completing the render: {status}; stderr: {stderr}")]
    Incomplete { status: String, stderr: String },
    #[error("render worker was cancelled")]
    Cancelled,
}

/// Bounded single-line view of the tail of a worker byte stream for error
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

/// Launches one `riffra-engine --render` process for each offline render request.
#[derive(Clone)]
pub(crate) struct RenderWorker {
    engine: PathBuf,
}

impl RenderWorker {
    /// Creates an adapter for an explicit engine executable.
    pub(crate) fn new(engine: PathBuf) -> Self {
        Self { engine }
    }

    fn render_with_cancellation(
        &self,
        request: OfflineRenderRequest,
        cancelled: &AtomicBool,
    ) -> Result<Vec<String>, RenderWorkerError> {
        if cancelled.load(Ordering::Acquire) {
            return Err(RenderWorkerError::Cancelled);
        }
        let payload = OfflineRenderEnvelope::RenderTimelineOffline {
            protocol_version: SIDECAR_PROTOCOL_VERSION,
            request: OfflineRenderRequestSpec {
                include_end_events: request.include_end_events,
                tail_seconds: request.tail_seconds,
                graph: request.graph,
                output: match request.output {
                    OfflineRenderTarget::Mixdown(destination) => OfflineRenderOutput::Mixdown {
                        destination: destination.to_string_lossy().into_owned(),
                    },
                    OfflineRenderTarget::Stems(outputs) => OfflineRenderOutput::Stems {
                        outputs: outputs
                            .into_iter()
                            .map(|(track_id, destination)| OfflineStemOutput {
                                track_id: track_id.clone(),
                                destination: destination.to_string_lossy().into_owned(),
                            })
                            .collect(),
                    },
                    OfflineRenderTarget::Captures(outputs) => OfflineRenderOutput::Capture {
                        outputs: outputs
                            .into_iter()
                            .map(|(target, destination)| OfflineCaptureOutput {
                                target,
                                destination: destination.to_string_lossy().into_owned(),
                            })
                            .collect(),
                    },
                },
                start_tick: request.start_tick,
                end_tick: request.end_tick,
                sample_rate: request.sample_rate,
                block_size: request.block_size,
                normalize: request.normalize,
                render_mode: request.render_mode,
            },
        };
        let encoded = serde_json::to_vec(&payload).map_err(RenderWorkerError::Encode)?;
        tracing::info!("starting offline render worker");
        let mut command = std::process::Command::new(&self.engine);
        command
            .arg("--render")
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = ChildGuard::new(
            riffra_host::spawn_managed_sidecar(command).map_err(RenderWorkerError::Spawn)?,
        );
        let process = child.child().ok_or_else(|| {
            RenderWorkerError::Wait(std::io::Error::other("render worker is unavailable"))
        })?;
        let mut request_pipe = process.stdin.take().ok_or_else(|| {
            RenderWorkerError::Write(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "render worker standard input is unavailable",
            ))
        })?;
        request_pipe
            .write_all(&encoded)
            .and_then(|()| request_pipe.write_all(b"\n"))
            .map_err(RenderWorkerError::Write)?;
        let stdout = process.stdout.take().ok_or_else(|| {
            RenderWorkerError::Wait(std::io::Error::other(
                "render worker standard output is unavailable",
            ))
        })?;
        let stderr = process.stderr.take().ok_or_else(|| {
            RenderWorkerError::Wait(std::io::Error::other(
                "render worker standard error is unavailable",
            ))
        })?;
        let stdout_reader = thread::spawn(move || read_stdout(stdout));
        let stderr_reader = thread::spawn(move || read_stderr_tail(stderr));
        let status = loop {
            if cancelled.load(Ordering::Acquire) {
                Self::stop_child(&mut child, request_pipe);
                let _ = stdout_reader.join();
                let _ = stderr_reader.join();
                return Err(RenderWorkerError::Cancelled);
            }
            let process = child.child().ok_or_else(|| {
                RenderWorkerError::Wait(std::io::Error::other("render worker is unavailable"))
            })?;
            match process.try_wait().map_err(RenderWorkerError::Wait)? {
                Some(status) => break status,
                None => thread::sleep(WORKER_POLL_INTERVAL),
            }
        };
        let stdout = stdout_reader
            .join()
            .map_err(|_| RenderWorkerError::Wait(std::io::Error::other("stdout reader panicked")))?
            .map_err(RenderWorkerError::Wait)?;
        let stderr = stderr_reader
            .join()
            .map_err(|_| RenderWorkerError::Wait(std::io::Error::other("stderr reader panicked")))?
            .map_err(RenderWorkerError::Wait)?;
        self.handle_output(Output {
            status,
            stdout,
            stderr,
        })
    }

    /// Asks the worker to stop by closing its request pipe, then kills it when it does not
    /// exit within the grace period.
    fn stop_child(child: &mut ChildGuard, request_pipe: ChildStdin) {
        drop(request_pipe);
        let deadline = Instant::now() + CANCEL_GRACE;
        while Instant::now() < deadline {
            let Some(process) = child.child() else {
                return;
            };
            match process.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(WORKER_POLL_INTERVAL),
                Err(_) => break,
            }
        }
        if let Some(process) = child.child() {
            let _ = process.kill();
            let _ = process.wait();
        }
    }

    fn handle_output(&self, output: Output) -> Result<Vec<String>, RenderWorkerError> {
        let response: RenderMessage = serde_json::from_slice(&output.stdout).map_err(|source| {
            RenderWorkerError::InvalidResponse {
                error: source,
                stdout: excerpt(&output.stdout),
                stderr: excerpt(&output.stderr),
            }
        })?;
        match response {
            RenderMessage::OfflineRenderComplete {
                frames,
                sample_rate,
                automation_warnings,
            } if output.status.success() => {
                tracing::info!(frames, sample_rate, "offline render worker completed");
                Ok(automation_warnings)
            }
            RenderMessage::OfflineRenderComplete { .. } => Err(RenderWorkerError::Incomplete {
                status: output.status.to_string(),
                stderr: excerpt(&output.stderr),
            }),
            RenderMessage::Error(error) => Err(RenderWorkerError::Rejected(error.message)),
        }
    }

    /// Runs one offline render while observing a cancellation flag.
    ///
    /// # Errors
    /// Returns a host-provided description when the render cannot be completed
    /// or the flag requests cancellation.
    pub(super) fn render_timeline_offline_cancellable(
        &self,
        request: OfflineRenderRequest,
        cancelled: &AtomicBool,
    ) -> Result<Vec<String>, String> {
        self.render_with_cancellation(request, cancelled)
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_engine::execution::{ExecutionGraph, GraphLoopRange, GraphTimebase};
    use std::sync::atomic::AtomicBool;

    fn empty_graph() -> ExecutionGraph {
        ExecutionGraph {
            automation: Vec::new(),
            mixer: riffra_engine::execution::GraphMixer::default(),
            mixdown: riffra_engine::execution::GraphMixdown::default(),
            timebase: GraphTimebase {
                ppq: 960,
                tempo_changes: vec![riffra_core::TempoChange {
                    tick: 0,
                    bpm: 120.0,
                }],
                time_signature_changes: vec![riffra_core::TimeSignatureChange {
                    tick: 0,
                    numerator: 4,
                    denominator: 4,
                }],
            },
            loop_range: GraphLoopRange {
                enabled: false,
                start_tick: 0,
                end_tick: 0,
            },
            punch_range: None,
            metronome_enabled: false,
            metronome_sound: riffra_core::MetronomeSound::Beep,
            master_gain_db: 0.0,
            tracks: Vec::new(),
        }
    }

    fn offline_request(destination: PathBuf) -> OfflineRenderRequest {
        OfflineRenderRequest {
            include_end_events: false,
            tail_seconds: 0.0,
            graph: empty_graph(),
            output: OfflineRenderTarget::Mixdown(destination),
            start_tick: 0,
            end_tick: 960,
            sample_rate: 48_000,
            block_size: 512,
            normalize: false,
            render_mode: riffra_core::RenderMode::Offline,
        }
    }

    #[test]
    fn explicit_worker_path_is_preserved() {
        // Arrange
        let path =
            PathBuf::from("workers").join(format!("riffra-engine{}", std::env::consts::EXE_SUFFIX));

        // Act
        let worker = RenderWorker::new(path.clone());

        // Assert
        assert_eq!(worker.engine, path);
    }

    #[test]
    fn worker_output_is_bounded() {
        // Arrange
        let stdout = vec![b'o'; MAX_STDOUT_BYTES + 1_024];
        let stderr = (0..MAX_STDERR_TAIL_BYTES + 16)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();

        // Act
        let captured_stdout = read_stdout(std::io::Cursor::new(stdout)).unwrap();
        let captured_stderr = read_stderr_tail(std::io::Cursor::new(stderr.clone())).unwrap();

        // Assert
        assert_eq!(captured_stdout.len(), MAX_STDOUT_BYTES);
        assert_eq!(
            captured_stderr,
            stderr[stderr.len() - MAX_STDERR_TAIL_BYTES..]
        );
    }

    #[test]
    fn cancellation_is_observed_before_worker_spawn() {
        let worker = RenderWorker::new(PathBuf::from("missing-render-worker"));
        let cancelled = AtomicBool::new(true);
        let request = offline_request(PathBuf::from("output.wav"));

        let error = worker
            .render_timeline_offline_cancellable(request, &cancelled)
            .unwrap_err();

        assert_eq!(error, "render worker was cancelled");
    }

    #[test]
    #[ignore = "requires a built riffra-engine executable"]
    fn renders_wave_without_an_audio_device() {
        // Arrange
        let executable =
            std::env::var_os("RIFFRA_ENGINE_BINARY").expect("RIFFRA_ENGINE_BINARY must be set");
        let destination = std::env::temp_dir().join(format!(
            "riffra-native-worker-render-{}.wav",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&destination);
        let worker = RenderWorker::new(executable.into());
        let request = offline_request(destination.clone());

        // Act
        worker
            .render_timeline_offline_cancellable(request, &AtomicBool::new(false))
            .expect("offline render should succeed");

        // Assert
        let wave = std::fs::read(&destination).expect("rendered WAV");
        assert!(wave.len() > 44);
        assert_eq!(&wave[..4], b"RIFF");
        assert_eq!(&wave[8..12], b"WAVE");
        std::fs::remove_file(destination).expect("rendered WAV cleanup");
    }
}
