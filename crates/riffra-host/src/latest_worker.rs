use std::{
    io,
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// A lazily started background worker that coalesces submissions into one
/// pending value and drains it before stopping.
pub(crate) struct LatestWorker<T: Send + 'static> {
    shared: Arc<Shared<T>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    process: Arc<dyn Fn(T) + Send + Sync>,
    delay: Duration,
    name: String,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
}

struct State<T> {
    pending: Option<T>,
    deadline: Option<Instant>,
    stop: bool,
    started: bool,
}

impl<T: Send + 'static> LatestWorker<T> {
    pub(crate) fn new(
        name: &str,
        delay: Duration,
        process: impl Fn(T) + Send + Sync + 'static,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State {
                    pending: None,
                    deadline: None,
                    stop: false,
                    started: false,
                }),
                ready: Condvar::new(),
            }),
            thread: Mutex::new(None),
            process: Arc::new(process),
            delay,
            name: name.to_owned(),
        }
    }

    pub(crate) fn submit(&self, value: T) -> io::Result<()> {
        self.update(move |pending| *pending = Some(value))
    }

    pub(crate) fn update(&self, update: impl FnOnce(&mut Option<T>)) -> io::Result<()> {
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| io::Error::other("background worker lock was poisoned"))?;
        if state.stop {
            return Err(io::Error::other("background worker is stopped"));
        }
        let was_empty = state.pending.is_none();
        update(&mut state.pending);
        if was_empty && state.pending.is_some() && !self.delay.is_zero() {
            state.deadline = Some(Instant::now() + self.delay);
        }
        if !state.started && state.pending.is_some() {
            let mut thread = self
                .thread
                .lock()
                .map_err(|_| io::Error::other("background worker thread lock was poisoned"))?;
            let shared = Arc::clone(&self.shared);
            let process = Arc::clone(&self.process);
            let name = self.name.clone();
            let handle = std::thread::Builder::new()
                .name(name)
                .spawn(move || run(shared, process))
                .map_err(|error| {
                    state.pending = None;
                    state.deadline = None;
                    io::Error::other(format!("background worker could not start: {error}"))
                })?;
            *thread = Some(handle);
            state.started = true;
        }
        self.shared.ready.notify_all();
        Ok(())
    }

    pub(crate) fn stop_and_join(&self) -> io::Result<()> {
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.stop = true;
            self.shared.ready.notify_all();
        }
        let worker = self
            .thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(worker) = worker
            && worker.join().is_err()
        {
            return Err(io::Error::other("background worker panicked"));
        }
        Ok(())
    }
}

impl<T: Send + 'static> Drop for LatestWorker<T> {
    fn drop(&mut self) {
        if let Err(error) = self.stop_and_join() {
            tracing::warn!(%error, "background worker could not stop on close");
        }
    }
}

fn run<T: Send + 'static>(shared: Arc<Shared<T>>, process: Arc<dyn Fn(T) + Send + Sync>) {
    loop {
        let mut state = match shared.state.lock() {
            Ok(state) => state,
            Err(_) => {
                tracing::warn!("background worker lock was poisoned");
                return;
            }
        };
        while !state.stop && state.pending.is_none() {
            state = match shared.ready.wait(state) {
                Ok(state) => state,
                Err(_) => return,
            };
        }
        if !state.stop
            && let Some(deadline) = state.deadline
        {
            let now = Instant::now();
            if now < deadline {
                let (_next, _) = match shared.ready.wait_timeout(state, deadline - now) {
                    Ok(result) => result,
                    Err(_) => return,
                };
                continue;
            }
        }
        let Some(value) = state.pending.take() else {
            if state.stop {
                return;
            }
            continue;
        };
        state.deadline = None;
        drop(state);
        process(value);
    }
}
