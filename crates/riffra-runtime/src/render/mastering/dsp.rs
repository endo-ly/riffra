use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};

const FACTOR: usize = 4;
const TAPS: usize = 33;
const DELAY: usize = (TAPS - 1) / 2;
const DELAY_FRAMES: usize = DELAY / FACTOR;
const HISTORY_FRAMES: usize = TAPS.div_ceil(FACTOR);
const MAX_TAPS_PER_PHASE: usize = HISTORY_FRAMES;

fn sinc(value: f64) -> f64 {
    if value.abs() < 1.0e-12 {
        1.0
    } else {
        let x = PI * value;
        x.sin() / x
    }
}

fn window(index: usize) -> f64 {
    let phase = TAU * index as f64 / (TAPS - 1) as f64;
    0.42 - 0.5 * phase.cos() + 0.08 * (2.0 * phase).cos()
}

fn up_coefficients() -> [[f64; MAX_TAPS_PER_PHASE]; FACTOR] {
    let mut coefficients = [[0.0_f64; MAX_TAPS_PER_PHASE]; FACTOR];
    for (phase, phase_coefficients) in coefficients.iter_mut().enumerate() {
        let mut sum = 0.0;
        for (k, coefficient) in phase_coefficients.iter_mut().enumerate() {
            let tap = phase + FACTOR * k;
            if tap < TAPS {
                *coefficient = window(tap) * sinc((tap as f64 - DELAY as f64) / FACTOR as f64);
                sum += *coefficient;
            }
        }
        for coefficient in phase_coefficients {
            *coefficient /= sum;
        }
    }
    coefficients
}

fn down_coefficients() -> [f64; TAPS] {
    let mut coefficients = [0.0_f64; TAPS];
    let mut sum = 0.0;
    for (tap, coefficient) in coefficients.iter_mut().enumerate() {
        *coefficient =
            window(tap) * sinc((tap as f64 - DELAY as f64) / FACTOR as f64) / FACTOR as f64;
        sum += *coefficient;
    }
    for coefficient in &mut coefficients {
        *coefficient /= sum;
    }
    coefficients
}

pub(super) struct Upsampler4 {
    channels: usize,
    coefficients: [[f64; MAX_TAPS_PER_PHASE]; FACTOR],
    history: Vec<f64>,
    latest: usize,
    arrived: u64,
}

impl Upsampler4 {
    pub(super) fn new(channels: usize) -> Self {
        Self {
            channels,
            coefficients: up_coefficients(),
            history: vec![0.0; HISTORY_FRAMES * channels],
            latest: HISTORY_FRAMES - 1,
            arrived: 0,
        }
    }

    pub(super) fn push(&mut self, input: &[f64], output: &mut Vec<f64>) {
        for frame in input.chunks_exact(self.channels) {
            self.process(Some(frame), output);
        }
    }

    pub(super) fn flush(&mut self, output: &mut Vec<f64>) {
        for _ in 0..DELAY_FRAMES {
            self.process(None, output);
        }
    }

    fn process(&mut self, frame: Option<&[f64]>, output: &mut Vec<f64>) {
        self.latest = (self.latest + 1) % HISTORY_FRAMES;
        let slot = self.latest * self.channels;
        if let Some(frame) = frame {
            self.history[slot..slot + self.channels].copy_from_slice(frame);
        } else {
            self.history[slot..slot + self.channels].fill(0.0);
        }
        self.arrived += 1;
        if self.arrived <= DELAY_FRAMES as u64 {
            return;
        }
        for phase in 0..FACTOR {
            for channel in 0..self.channels {
                let mut sum = 0.0;
                for (k, coefficient) in self.coefficients[phase].iter().enumerate() {
                    if *coefficient == 0.0 {
                        continue;
                    }
                    let past = (self.latest + HISTORY_FRAMES - k % HISTORY_FRAMES) % HISTORY_FRAMES;
                    sum += *coefficient * self.history[past * self.channels + channel];
                }
                output.push(sum);
            }
        }
    }
}

pub(super) struct Downsampler4 {
    channels: usize,
    coefficients: [f64; TAPS],
    history: Vec<f64>,
    latest: usize,
    arrived: u64,
}

impl Downsampler4 {
    pub(super) fn new(channels: usize) -> Self {
        Self {
            channels,
            coefficients: down_coefficients(),
            history: vec![0.0; TAPS * channels],
            latest: TAPS - 1,
            arrived: 0,
        }
    }

    pub(super) fn push(&mut self, input: &[f64], output: &mut Vec<f64>) {
        for frame in input.chunks_exact(self.channels) {
            self.process(Some(frame), output);
        }
    }

    pub(super) fn flush(&mut self, output: &mut Vec<f64>) {
        for _ in 0..DELAY {
            self.process(None, output);
        }
    }

    fn process(&mut self, frame: Option<&[f64]>, output: &mut Vec<f64>) {
        self.latest = (self.latest + 1) % TAPS;
        let slot = self.latest * self.channels;
        if let Some(frame) = frame {
            self.history[slot..slot + self.channels].copy_from_slice(frame);
        } else {
            self.history[slot..slot + self.channels].fill(0.0);
        }
        self.arrived += 1;
        let current = self.arrived - 1;
        if current < DELAY as u64 || !(current - DELAY as u64).is_multiple_of(FACTOR as u64) {
            return;
        }
        for channel in 0..self.channels {
            let mut sum = 0.0;
            for (tap, coefficient) in self.coefficients.iter().enumerate() {
                let past = (self.latest + TAPS - tap % TAPS) % TAPS;
                sum += *coefficient * self.history[past * self.channels + channel];
            }
            output.push(sum);
        }
    }
}

pub(super) struct LookaheadLimiter {
    channels: usize,
    lookahead: usize,
    ceiling: f64,
    attack_step: f64,
    release_alpha: f64,
    ring: Vec<f64>,
    required: Vec<f64>,
    arrived: u64,
    gain: f64,
    minimums: VecDeque<(u64, f64)>,
}

impl LookaheadLimiter {
    pub(super) fn new(channels: usize, high_rate: u32, ceiling: f64) -> Self {
        let lookahead = ((high_rate as f64 * 0.005).round() as usize).max(1);
        let release_samples = (high_rate as f64 * 0.05).max(1.0);
        Self {
            channels,
            lookahead,
            ceiling,
            attack_step: 1.0 / lookahead as f64,
            release_alpha: 1.0 - (-1.0 / release_samples).exp(),
            ring: vec![0.0; (lookahead + 1) * channels],
            required: vec![1.0; lookahead + 1],
            arrived: 0,
            gain: 1.0,
            minimums: VecDeque::new(),
        }
    }

    pub(super) fn push(&mut self, input: &[f64], output: &mut Vec<f64>) {
        for frame in input.chunks_exact(self.channels) {
            self.process(Some(frame), output);
        }
    }

    pub(super) fn flush(&mut self, output: &mut Vec<f64>) {
        for _ in 0..self.lookahead {
            self.process(None, output);
        }
    }

    fn process(&mut self, frame: Option<&[f64]>, output: &mut Vec<f64>) {
        let capacity = self.lookahead + 1;
        let current = self.arrived;
        let slot = (current as usize) % capacity;
        let mut peak = 0.0_f64;
        match frame {
            Some(frame) => {
                for &sample in frame {
                    peak = peak.max(sample.abs());
                }
                self.ring[slot * self.channels..(slot + 1) * self.channels].copy_from_slice(frame);
            }
            None => {
                self.ring[slot * self.channels..(slot + 1) * self.channels].fill(0.0);
            }
        }
        let frame_required = if peak > self.ceiling {
            self.ceiling / peak
        } else {
            1.0
        };
        self.required[slot] = frame_required;
        while self
            .minimums
            .back()
            .is_some_and(|(_, value)| *value >= frame_required)
        {
            self.minimums.pop_back();
        }
        self.minimums.push_back((current, frame_required));
        self.arrived += 1;
        if current < self.lookahead as u64 {
            return;
        }
        let target_index = current - self.lookahead as u64;
        while self
            .minimums
            .front()
            .is_some_and(|(index, _)| *index < target_index)
        {
            self.minimums.pop_front();
        }
        let future_minimum = self.minimums.front().map_or(1.0, |(_, value)| *value);
        if future_minimum < self.gain {
            self.gain = (self.gain - self.attack_step).max(future_minimum);
        } else if future_minimum > self.gain {
            self.gain += (future_minimum - self.gain) * self.release_alpha;
        }
        let target_slot = (target_index as usize) % capacity;
        let current_required = self.required[target_slot];
        let applied = self.gain.min(current_required);
        self.gain = applied;
        for channel in 0..self.channels {
            output.push(self.ring[target_slot * self.channels + channel] * applied);
        }
    }
}

pub(super) struct MasteringPipeline {
    upsampler: Upsampler4,
    limiter: LookaheadLimiter,
    downsampler: Downsampler4,
    high: Vec<f64>,
    limited: Vec<f64>,
}

impl MasteringPipeline {
    pub(super) fn new(channels: usize, sample_rate: u32, ceiling: f64) -> Result<Self, String> {
        let high_rate = sample_rate
            .checked_mul(4)
            .ok_or("oversampled sample rate overflows")?;
        Ok(Self {
            upsampler: Upsampler4::new(channels),
            limiter: LookaheadLimiter::new(channels, high_rate, ceiling),
            downsampler: Downsampler4::new(channels),
            high: Vec::new(),
            limited: Vec::new(),
        })
    }

    pub(super) fn push(&mut self, input: &[f64], output: &mut Vec<f64>) {
        self.high.clear();
        self.limited.clear();
        self.upsampler.push(input, &mut self.high);
        self.limiter.push(&self.high, &mut self.limited);
        self.downsampler.push(&self.limited, output);
    }

    pub(super) fn flush(&mut self, output: &mut Vec<f64>) {
        self.high.clear();
        self.upsampler.flush(&mut self.high);
        self.limited.clear();
        self.limiter.push(&self.high, &mut self.limited);
        self.downsampler.push(&self.limited, output);
        self.limited.clear();
        self.limiter.flush(&mut self.limited);
        self.downsampler.push(&self.limited, output);
        self.downsampler.flush(output);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polyphase_stages_preserve_frame_count_and_dc_level() {
        // Arrange
        let channels = 2;
        let frames = 1024;
        let mut input = Vec::with_capacity(frames * channels);
        for _ in 0..frames {
            input.push(0.25);
            input.push(-0.125);
        }
        let mut upsampler = Upsampler4::new(channels);
        let mut high = Vec::new();

        // Act
        upsampler.push(&input, &mut high);
        upsampler.flush(&mut high);

        // Assert
        assert_eq!(high.len(), input.len() * FACTOR);
        for frame in high.chunks_exact(channels).skip(16).take(frames - 32) {
            assert!((frame[0] - 0.25).abs() < 1.0e-3);
            assert!((frame[1] + 0.125).abs() < 1.0e-3);
        }

        // Arrange
        let mut downsampler = Downsampler4::new(channels);
        let mut output = Vec::new();

        // Act
        downsampler.push(&high, &mut output);
        downsampler.flush(&mut output);

        // Assert
        assert_eq!(output.len(), input.len());
        for (actual, expected) in output
            .chunks_exact(channels)
            .skip(16)
            .take(frames - 32)
            .zip(input.chunks_exact(channels).skip(16))
        {
            assert!((actual[0] - expected[0]).abs() < 1.0e-3);
            assert!((actual[1] - expected[1]).abs() < 1.0e-3);
        }
    }

    #[test]
    fn pipeline_limits_peaks_and_preserves_frame_count() {
        // Arrange
        let channels = 1;
        let sample_rate = 48_000;
        let frames = sample_rate as usize / 10;
        let ceiling = 0.5;
        let mut input = vec![0.0; frames];
        for (index, sample) in input.iter_mut().enumerate() {
            *sample = ((index as f64) * 1000.0 * std::f64::consts::TAU / f64::from(sample_rate))
                .sin()
                * 0.25;
        }
        input[frames / 2] = 1.0;
        let mut pipeline = MasteringPipeline::new(channels, sample_rate, ceiling).unwrap();
        let mut output = Vec::new();

        // Act
        for chunk in input.chunks(4096) {
            pipeline.push(chunk, &mut output);
        }
        pipeline.flush(&mut output);

        // Assert
        assert_eq!(output.len(), frames);
        assert!(output.iter().all(|sample| sample.abs() <= ceiling + 1.0e-6));
        assert!(input.iter().any(|sample| sample.abs() > ceiling));
    }
}
