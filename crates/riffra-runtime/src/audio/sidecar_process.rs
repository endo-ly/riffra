use super::error::NativeAudioError;
use std::collections::HashSet;
use std::io::Write;
use std::process::{Child, ChildStdin};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Owned process handle retained by the supervisor for command writes and
/// explicit termination.
pub(crate) struct ChildProcess {
    pub(crate) child: Child,
    pub(crate) stdin: ChildStdin,
}

impl ChildProcess {
    pub(crate) fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.stdin.write_all(bytes)?;
        self.stdin.flush()
    }

    pub(crate) fn kill(mut self) -> std::io::Result<()> {
        let kill_result = self.child.kill();
        let wait_result = self.child.wait();
        kill_result.and(wait_result.map(|_| ()))
    }
}

#[derive(Default)]
struct SidecarReadinessState {
    generation: u64,
    ready_generation: u64,
    terminated_generation: u64,
    shutting_down: bool,
    startup_failure: Option<(u64, NativeAudioError)>,
}

impl SidecarReadinessState {
    fn is_ready(&self, generation: u64) -> bool {
        self.generation == generation && self.ready_generation == generation
    }

    fn failed_startup(&self, generation: u64) -> bool {
        self.startup_failure
            .as_ref()
            .is_some_and(|(failed, _)| *failed == generation)
    }
}

/// Owns the isolated process handle and generation/lifecycle markers. It does
/// not know how commands are encoded or how recovery restores controls.
#[derive(Clone)]
pub(crate) struct SidecarProcess {
    pub(crate) child: Arc<Mutex<Option<ChildProcess>>>,
    pub(crate) startup_transition_gate: Arc<Mutex<()>>,
    readiness: Arc<(Mutex<SidecarReadinessState>, Condvar)>,
    pub(crate) command_gate: Arc<Mutex<()>>,
    pub(crate) terminated_generations: Arc<(Mutex<HashSet<u64>>, Condvar)>,
    pub(crate) planned_terminations: Arc<Mutex<HashSet<u64>>>,
}

impl SidecarProcess {
    pub(crate) fn new(shutting_down: bool) -> Self {
        Self {
            child: Arc::new(Mutex::new(None)),
            startup_transition_gate: Arc::new(Mutex::new(())),
            readiness: Arc::new((
                Mutex::new(SidecarReadinessState {
                    shutting_down,
                    ..SidecarReadinessState::default()
                }),
                Condvar::new(),
            )),
            command_gate: Arc::new(Mutex::new(())),
            terminated_generations: Arc::new((Mutex::new(HashSet::new()), Condvar::new())),
            planned_terminations: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SidecarReadinessState> {
        self.readiness
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn notify_all(&self) {
        self.readiness.1.notify_all();
    }

    pub(crate) fn next_generation(&self) -> u64 {
        let _transition = self
            .startup_transition_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut readiness = self.lock();
        readiness.generation = readiness.generation.saturating_add(1);
        let generation = readiness.generation;
        drop(readiness);
        self.notify_all();
        generation
    }

    pub(crate) fn current_generation(&self) -> u64 {
        self.lock().generation
    }

    pub(crate) fn is_ready(&self, generation: u64) -> bool {
        self.lock().is_ready(generation)
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.lock().shutting_down
    }

    pub(crate) fn wait_for_ready(&self, generation: u64, timeout: Duration) -> bool {
        if self.is_ready(generation) {
            return true;
        }
        let (readiness, changed) = &*self.readiness;
        let guard = readiness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (state, _) = changed
            .wait_timeout_while(guard, timeout, |state| {
                !state.is_ready(generation)
                    && state.generation == generation
                    && state.terminated_generation != generation
                    && !state.failed_startup(generation)
                    && !state.shutting_down
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.is_ready(generation)
    }

    pub(crate) fn wait_for_next_generation(
        &self,
        generation: u64,
        timeout: Duration,
    ) -> Option<u64> {
        let (readiness, changed) = &*self.readiness;
        let guard = readiness
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.generation > generation {
            return Some(guard.generation);
        }
        let (guard, _) = changed
            .wait_timeout_while(guard, timeout, |state| {
                state.generation <= generation && !state.shutting_down
            })
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (guard.generation > generation).then_some(guard.generation)
    }

    pub(crate) fn is_terminated(&self, generation: u64) -> bool {
        generation != 0 && self.lock().terminated_generation == generation
    }

    pub(crate) fn mark_ready(&self, generation: u64) {
        let mut readiness = self.lock();
        readiness.ready_generation = generation;
        drop(readiness);
        self.notify_all();
    }

    /// Records that a generation failed its handshake and will never be ready.
    pub(crate) fn fail_startup(&self, generation: u64, error: NativeAudioError) {
        let mut readiness = self.lock();
        readiness.startup_failure = Some((generation, error));
        drop(readiness);
        self.notify_all();
    }

    /// Returns the handshake failure of a generation, if any.
    pub(crate) fn startup_failure(&self, generation: u64) -> Option<NativeAudioError> {
        self.lock()
            .startup_failure
            .as_ref()
            .filter(|(failed, _)| *failed == generation)
            .map(|(_, error)| error.clone())
    }

    pub(crate) fn begin_shutdown(&self) {
        let mut readiness = self.lock();
        readiness.shutting_down = true;
        drop(readiness);
        self.notify_all();
    }

    pub(crate) fn mark_planned_termination(&self, generation: u64) {
        if let Ok(mut planned) = self.planned_terminations.lock() {
            planned.insert(generation);
        }
    }

    pub(crate) fn take_planned_termination(&self, generation: u64) -> bool {
        self.planned_terminations
            .lock()
            .map(|mut planned| planned.remove(&generation))
            .unwrap_or(false)
    }

    pub(crate) fn wait_for_termination(&self, generation: u64, timeout: Duration) -> bool {
        let (terminated, changed) = &*self.terminated_generations;
        let guard = match terminated.lock() {
            Ok(guard) => guard,
            Err(_) => return false,
        };
        let (mut guard, _) = match changed.wait_timeout_while(guard, timeout, |generations| {
            !generations.contains(&generation)
        }) {
            Ok(result) => result,
            Err(_) => return false,
        };
        guard.remove(&generation)
    }

    pub(crate) fn mark_terminated(&self, generation: u64) {
        let _transition = self
            .startup_transition_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut readiness = self.lock();
        readiness.terminated_generation = readiness.terminated_generation.max(generation);
        drop(readiness);
        self.notify_all();
        let (terminated, changed) = &*self.terminated_generations;
        if let Ok(mut generations) = terminated.lock() {
            generations.insert(generation);
            changed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planned_termination_is_consumed_once() {
        let process = SidecarProcess::new(false);
        process.mark_planned_termination(3);

        assert!(process.take_planned_termination(3));
        assert!(!process.take_planned_termination(3));
    }

    #[test]
    fn readiness_is_scoped_to_the_sidecar_generation() {
        let process = SidecarProcess::new(false);
        let first_generation = process.next_generation();

        assert!(!process.wait_for_ready(first_generation, Duration::ZERO));

        process.mark_ready(first_generation);
        assert!(process.wait_for_ready(first_generation, Duration::ZERO));

        let second_generation = process.next_generation();
        assert!(!process.wait_for_ready(second_generation, Duration::ZERO));
        assert!(!process.is_ready(first_generation));
    }

    #[test]
    fn waits_for_a_replacement_generation_after_termination() {
        let process = Arc::new(SidecarProcess::new(false));
        let first_generation = process.next_generation();
        process.mark_terminated(first_generation);

        let waiter_process = Arc::clone(&process);
        let waiter = std::thread::spawn(move || {
            waiter_process.wait_for_next_generation(first_generation, Duration::from_secs(1))
        });
        let second_generation = process.next_generation();

        assert_eq!(waiter.join().unwrap(), Some(second_generation));
    }

    #[test]
    fn shutdown_wakes_a_readiness_wait() {
        let process = Arc::new(SidecarProcess::new(false));
        let generation = process.next_generation();
        let waiter_process = Arc::clone(&process);
        let waiter = std::thread::spawn(move || {
            waiter_process.wait_for_ready(generation, Duration::from_secs(30))
        });
        std::thread::sleep(Duration::from_millis(20));

        process.begin_shutdown();

        assert!(!waiter.join().unwrap());
        assert!(process.is_shutting_down());
    }
}
