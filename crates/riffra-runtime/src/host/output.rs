use riffra_control::{ErrorCode, ProtocolError};
use riffra_engine::audio::{
    AudioSupervisor, NativeAudioResult, OutputBlockCloseReason, OutputBlockQueue,
    OutputBlockReceive,
};
use riffra_engine::runtime::{RuntimeError, RuntimeReconciler};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

trait OutputEngine: Send + Sync + 'static {
    fn open_tap(&self, silence_device: bool, queue: Arc<OutputBlockQueue>)
    -> NativeAudioResult<()>;
    fn close_tap(&self) -> NativeAudioResult<()>;
    fn recording_active(&self) -> NativeAudioResult<bool>;
    fn pause(&self) -> Result<(), RuntimeError>;
}

struct HostOutputEngine {
    audio: AudioSupervisor,
    runtime: Arc<RuntimeReconciler<AudioSupervisor>>,
}

impl OutputEngine for HostOutputEngine {
    fn open_tap(
        &self,
        silence_device: bool,
        queue: Arc<OutputBlockQueue>,
    ) -> NativeAudioResult<()> {
        self.audio
            .ephemeral()
            .open_output_tap(silence_device, queue)
            .map(drop)
    }

    fn close_tap(&self) -> NativeAudioResult<()> {
        self.audio.ephemeral().close_output_tap().map(drop)
    }

    fn recording_active(&self) -> NativeAudioResult<bool> {
        let status = self.audio.query().status()?;
        Ok(status.recording.active || status.recording.processing)
    }

    fn pause(&self) -> Result<(), RuntimeError> {
        self.runtime.pause().map(drop)
    }
}

fn runtime_unavailable(message: impl Into<String>) -> ProtocolError {
    ProtocolError::new(ErrorCode::RuntimeUnavailable, message)
}

enum OutputListenerRequest {
    Attach {
        silence_device: bool,
        reply: Sender<Result<OutputListener, ProtocolError>>,
    },
    Released {
        id: u64,
    },
    Shutdown,
}

/// One connection receiving the engine's output; dropping it releases the tap.
pub(crate) struct OutputListener {
    id: u64,
    queue: Arc<OutputBlockQueue>,
    sender: Sender<OutputListenerRequest>,
}

impl OutputListener {
    pub(crate) fn recv_timeout(&self, timeout: Duration) -> OutputBlockReceive {
        self.queue.recv_timeout(timeout)
    }
}

impl Drop for OutputListener {
    fn drop(&mut self) {
        let _ = self
            .sender
            .send(OutputListenerRequest::Released { id: self.id });
    }
}

/// The thread that owns which connection listens and applies every change in order.
pub(crate) struct OutputListeners {
    sender: Sender<OutputListenerRequest>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl OutputListeners {
    pub(crate) fn start(
        audio: AudioSupervisor,
        runtime: Arc<RuntimeReconciler<AudioSupervisor>>,
        safe_mode: bool,
    ) -> Result<Self, String> {
        Self::start_with_engine(Arc::new(HostOutputEngine { audio, runtime }), safe_mode)
    }

    fn start_with_engine(engine: Arc<dyn OutputEngine>, safe_mode: bool) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let worker_sender = sender.clone();
        let thread = thread::Builder::new()
            .name("riffra-host-output-listener".into())
            .spawn(move || {
                run_worker(worker_sender, receiver, engine, safe_mode);
            })
            .map_err(|error| format!("output listener thread could not start: {error}"))?;
        Ok(Self {
            sender,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub(crate) fn attach(&self, silence_device: bool) -> Result<OutputListener, ProtocolError> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(OutputListenerRequest::Attach {
                silence_device,
                reply: reply_sender,
            })
            .map_err(|_| runtime_unavailable("Riffra Host output listeners have stopped"))?;
        reply_receiver
            .recv()
            .map_err(|_| runtime_unavailable("Riffra Host output listeners have stopped"))?
    }

    pub(crate) fn shutdown(&self) {
        let handle = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        let Some(handle) = handle else {
            return;
        };
        let _ = self.sender.send(OutputListenerRequest::Shutdown);
        if handle.join().is_err() {
            tracing::warn!("output listener worker panicked");
        }
    }
}

impl Drop for OutputListeners {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct ActiveListener {
    id: u64,
    silence_device: bool,
    queue: Arc<OutputBlockQueue>,
}

struct OutputListenerWorker {
    sender: Sender<OutputListenerRequest>,
    engine: Arc<dyn OutputEngine>,
    safe_mode: bool,
    next_id: u64,
    current: Option<ActiveListener>,
}

impl OutputListenerWorker {
    fn attach(&mut self, silence_device: bool) -> Result<OutputListener, ProtocolError> {
        if self.safe_mode {
            return Err(runtime_unavailable(
                "Safe Mode keeps the audio engine offline",
            ));
        }
        let previous = self.current.take();
        if let Some(previous) = &previous {
            previous.queue.close(OutputBlockCloseReason::Replaced);
        }
        let queue = Arc::new(OutputBlockQueue::default());
        match self.engine.open_tap(silence_device, Arc::clone(&queue)) {
            Ok(()) => {
                self.next_id = self.next_id.wrapping_add(1);
                let id = self.next_id;
                self.current = Some(ActiveListener {
                    id,
                    silence_device,
                    queue: Arc::clone(&queue),
                });
                Ok(OutputListener {
                    id,
                    queue,
                    sender: self.sender.clone(),
                })
            }
            Err(error) => {
                if let Some(previous) = previous {
                    self.clean_up(previous.silence_device);
                } else {
                    self.release_tap();
                }
                Err(runtime_unavailable(error.to_string()))
            }
        }
    }

    fn release(&mut self, id: u64) {
        if self
            .current
            .as_ref()
            .is_some_and(|listener| listener.id == id)
        {
            self.close_current();
        }
    }

    fn close_current(&mut self) {
        if let Some(listener) = self.current.take() {
            listener.queue.close(OutputBlockCloseReason::Released);
            self.clean_up(listener.silence_device);
        }
    }

    fn clean_up(&self, silence_device: bool) {
        if silence_device {
            match self.engine.recording_active() {
                Ok(true) => {}
                Ok(false) => {
                    if let Err(error) = self.engine.pause() {
                        tracing::warn!(
                            %error,
                            "output listener could not pause playback before releasing the tap"
                        );
                    }
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "recording state could not be read; skipping pause before releasing the output tap"
                    );
                }
            }
        }
        self.release_tap();
    }

    fn release_tap(&self) {
        if let Err(error) = self.engine.close_tap() {
            tracing::warn!(%error, "output tap could not be closed");
        }
    }
}

fn run_worker(
    sender: Sender<OutputListenerRequest>,
    receiver: Receiver<OutputListenerRequest>,
    engine: Arc<dyn OutputEngine>,
    safe_mode: bool,
) {
    let mut worker = OutputListenerWorker {
        sender,
        engine,
        safe_mode,
        next_id: 0,
        current: None,
    };
    while let Ok(request) = receiver.recv() {
        match request {
            OutputListenerRequest::Attach {
                silence_device,
                reply,
            } => {
                let result = worker.attach(silence_device);
                let _ = reply.send(result);
            }
            OutputListenerRequest::Released { id } => worker.release(id),
            OutputListenerRequest::Shutdown => {
                worker.close_current();
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_engine::audio::NativeAudioError;
    use std::time::Instant;

    #[derive(Default)]
    struct FakeState {
        events: Vec<String>,
        open_fails: bool,
        recording: bool,
        pause_fails: bool,
    }

    struct FakeEngine {
        state: Mutex<FakeState>,
    }

    impl FakeEngine {
        fn new() -> Self {
            Self {
                state: Mutex::new(FakeState::default()),
            }
        }

        fn record(&self, event: &str) {
            self.state.lock().unwrap().events.push(event.into());
        }

        fn events(&self) -> Vec<String> {
            self.state.lock().unwrap().events.clone()
        }

        fn set_open_fails(&self, fails: bool) {
            self.state.lock().unwrap().open_fails = fails;
        }

        fn set_recording(&self, recording: bool) {
            self.state.lock().unwrap().recording = recording;
        }

        fn set_pause_fails(&self, fails: bool) {
            self.state.lock().unwrap().pause_fails = fails;
        }

        fn wait_for(&self, event: &str, count: usize) {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if self
                    .events()
                    .iter()
                    .filter(|recorded| *recorded == event)
                    .count()
                    >= count
                {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {count} {event}: {:?}",
                    self.events()
                );
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl OutputEngine for FakeEngine {
        fn open_tap(
            &self,
            silence_device: bool,
            _queue: Arc<OutputBlockQueue>,
        ) -> NativeAudioResult<()> {
            let mut state = self.state.lock().unwrap();
            state.events.push(format!("open:{silence_device}"));
            if state.open_fails {
                Err(NativeAudioError::process("tap could not open"))
            } else {
                Ok(())
            }
        }

        fn close_tap(&self) -> NativeAudioResult<()> {
            self.record("close");
            Ok(())
        }

        fn recording_active(&self) -> NativeAudioResult<bool> {
            Ok(self.state.lock().unwrap().recording)
        }

        fn pause(&self) -> Result<(), RuntimeError> {
            self.record("pause");
            if self.state.lock().unwrap().pause_fails {
                Err(RuntimeError::NativeRejected("pause refused".into()))
            } else {
                Ok(())
            }
        }
    }

    fn listeners() -> (Arc<FakeEngine>, OutputListeners) {
        let engine = Arc::new(FakeEngine::new());
        let listeners =
            OutputListeners::start_with_engine(Arc::clone(&engine) as Arc<dyn OutputEngine>, false)
                .unwrap();
        (engine, listeners)
    }

    #[test]
    fn a_silent_listener_pauses_before_the_tap_is_released() {
        let (engine, listeners) = listeners();
        let listener = listeners.attach(true).unwrap();

        drop(listener);

        engine.wait_for("close", 1);
        assert_eq!(engine.events(), ["open:true", "pause", "close"]);
        listeners.shutdown();
    }

    #[test]
    fn releasing_a_replaced_listener_changes_nothing() {
        let (engine, listeners) = listeners();
        let first = listeners.attach(true).unwrap();
        let second = listeners.attach(false).unwrap();

        drop(first);
        let third = listeners.attach(false).unwrap();

        assert_eq!(engine.events(), ["open:true", "open:false", "open:false"]);
        drop(second);
        drop(third);
        engine.wait_for("close", 1);
        assert_eq!(
            engine.events(),
            ["open:true", "open:false", "open:false", "close"]
        );
        listeners.shutdown();
    }

    #[test]
    fn a_failed_replacement_releases_the_previous_listeners_silence() {
        let (engine, listeners) = listeners();
        engine.set_open_fails(true);
        assert!(matches!(
            listeners.attach(true),
            Err(error) if error.code == ErrorCode::RuntimeUnavailable
        ));
        assert_eq!(engine.events(), ["open:true", "close"]);

        engine.set_open_fails(false);
        let first = listeners.attach(true).unwrap();
        engine.set_open_fails(true);

        let failed = listeners.attach(true);

        assert!(matches!(
            failed,
            Err(error) if error.code == ErrorCode::RuntimeUnavailable
        ));
        assert_eq!(
            engine.events(),
            [
                "open:true",
                "close",
                "open:true",
                "open:true",
                "pause",
                "close"
            ]
        );
        assert!(matches!(
            first.recv_timeout(Duration::from_millis(1)),
            OutputBlockReceive::Closed(OutputBlockCloseReason::Replaced)
        ));
        drop(first);
        engine.set_open_fails(false);
        let second = listeners.attach(false).unwrap();
        assert_eq!(
            engine.events(),
            [
                "open:true",
                "close",
                "open:true",
                "open:true",
                "pause",
                "close",
                "open:false"
            ]
        );
        drop(second);
        listeners.shutdown();
    }

    #[test]
    fn recording_skips_pause_and_a_failed_pause_still_releases_the_tap() {
        let (engine, listeners) = listeners();
        let recording = listeners.attach(true).unwrap();
        engine.set_recording(true);

        drop(recording);
        engine.wait_for("close", 1);
        assert_eq!(engine.events(), ["open:true", "close"]);

        engine.set_recording(false);
        engine.set_pause_fails(true);
        let failing_pause = listeners.attach(true).unwrap();
        drop(failing_pause);
        engine.wait_for("close", 2);
        assert_eq!(
            engine.events(),
            ["open:true", "close", "open:true", "pause", "close"]
        );
        listeners.shutdown();
    }

    #[test]
    fn shutdown_rejects_new_listeners_and_releases_the_current_one() {
        let (engine, listeners) = listeners();
        let listener = listeners.attach(true).unwrap();

        listeners.shutdown();

        assert!(matches!(
            listeners.attach(false),
            Err(error) if error.code == ErrorCode::RuntimeUnavailable
        ));
        assert_eq!(engine.events(), ["open:true", "pause", "close"]);
        assert!(matches!(
            listener.recv_timeout(Duration::from_millis(1)),
            OutputBlockReceive::Closed(OutputBlockCloseReason::Released)
        ));
    }
}
