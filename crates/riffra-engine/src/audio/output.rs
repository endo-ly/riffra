//! Bounded queue for the engine's final output blocks.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const OUTPUT_BLOCK_QUEUE_CAPACITY: usize = 10;

/// One block of the engine's final output.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputBlock {
    pub sample_rate: u32,
    pub clock_generation: u64,
    pub audio_clock_sample: u64,
    /// 16-bit little-endian interleaved stereo.
    pub samples: Vec<u8>,
}

/// Why an output queue stopped accepting blocks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutputBlockCloseReason {
    Released,
    Replaced,
}

/// The result of waiting for one output block.
#[derive(Debug, Eq, PartialEq)]
pub enum OutputBlockReceive {
    Block(OutputBlock),
    Timeout,
    Closed(OutputBlockCloseReason),
}

#[derive(Debug, Default)]
struct OutputBlockQueueState {
    blocks: VecDeque<OutputBlock>,
    closed: Option<OutputBlockCloseReason>,
}

/// Bounded queue that drops its oldest block when the listener falls behind.
#[derive(Debug, Default)]
pub struct OutputBlockQueue {
    state: Mutex<OutputBlockQueueState>,
    ready: Condvar,
}

impl OutputBlockQueue {
    /// Enqueues one block without waiting, dropping the oldest block when full.
    pub fn push(&self, block: OutputBlock) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed.is_some() {
            return;
        }
        if state.blocks.len() >= OUTPUT_BLOCK_QUEUE_CAPACITY {
            state.blocks.pop_front();
        }
        state.blocks.push_back(block);
        self.ready.notify_one();
    }

    /// Waits for the next block, the timeout, or closure of the queue.
    pub fn recv_timeout(&self, timeout: Duration) -> OutputBlockReceive {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(block) = state.blocks.pop_front() {
                return OutputBlockReceive::Block(block);
            }
            if let Some(reason) = state.closed {
                return OutputBlockReceive::Closed(reason);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return OutputBlockReceive::Timeout;
            }
            let (next, _) = self
                .ready
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next;
        }
    }

    /// Closes the queue and drops its queued blocks.
    pub fn close(&self, reason: OutputBlockCloseReason) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.closed.get_or_insert(reason);
        state.blocks.clear();
        self.ready.notify_all();
    }
}
