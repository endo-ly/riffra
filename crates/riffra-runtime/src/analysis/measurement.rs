//! Shared streaming PCM and loudness measurements of existing WAVs.
use ebur128::{EbuR128, Mode};
use riffra_api::output::{AnalysisSectionMeasurement, BandLevels, RangeLoudness, RangePeak};
use riffra_api::{
    output::{AnalysisMeasuredSource, LoudnessMeasurement, LoudnessReadout, MeasurementState},
    params::MeasurementRange,
};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK_FRAMES: usize = 8192;

fn empty_section(
    name: Option<String>,
    start_seconds: f64,
    end_seconds: f64,
) -> AnalysisSectionMeasurement {
    AnalysisSectionMeasurement {
        name,
        start_seconds,
        end_seconds,
        loudness: None,
        bands: BandLevels {
            low_db: None,
            mid_db: None,
            high_db: None,
        },
    }
}

struct LoudnessFrame {
    start_seconds: f64,
    end_seconds: f64,
    momentary: f64,
    true_peak_db: f64,
}

pub(crate) struct LoudnessSummary {
    pub(crate) integrated_lufs: f64,
    pub(crate) true_peak_db: f64,
    pub(crate) loudness_range_lu: f64,
}

impl LoudnessSummary {
    pub(crate) fn to_measurement(&self) -> Result<LoudnessMeasurement, String> {
        let finite = |value: f64, field: &str| {
            value
                .is_finite()
                .then_some(value)
                .ok_or_else(|| format!("loudness measurement is missing finite {field}"))
        };
        Ok(LoudnessMeasurement {
            integrated_lufs: finite(self.integrated_lufs, "integrated_lufs")?,
            true_peak_db: finite(self.true_peak_db, "true_peak_db")?,
            loudness_range_lu: finite(self.loudness_range_lu, "loudness_range_lu")?,
        })
    }
}

pub(crate) struct MeterOutput {
    pub(crate) loudness: LoudnessSummary,
    frames: Vec<LoudnessFrame>,
}

pub(crate) struct LoudnessMeter {
    analyzer: EbuR128,
    channels: usize,
    sample_rate: u32,
    block_frames: usize,
    pending: Vec<f64>,
    blocks: u64,
    frames: Vec<LoudnessFrame>,
}

fn max_true_peak_db(
    channels: usize,
    mut peak: impl FnMut(u32) -> Result<f64, ebur128::Error>,
) -> Result<f64, String> {
    let mut maximum = 0.0_f64;
    for channel in 0..channels as u32 {
        maximum = maximum
            .max(peak(channel).map_err(|error| format!("true peak measurement failed: {error}"))?);
    }
    Ok(if maximum > 0.0 {
        20.0 * maximum.log10()
    } else {
        f64::NEG_INFINITY
    })
}

impl LoudnessMeter {
    pub(crate) fn new(channels: u32, sample_rate: u32) -> Result<Self, String> {
        let analyzer =
            EbuR128::new(channels, sample_rate, Mode::I | Mode::LRA | Mode::TRUE_PEAK)
                .map_err(|error| format!("loudness meter could not be initialized: {error}"))?;
        let channels = channels as usize;
        let block_frames = (sample_rate as usize + 5) / 10;
        Ok(Self {
            analyzer,
            channels,
            sample_rate,
            block_frames,
            pending: Vec::with_capacity(block_frames * channels),
            blocks: 0,
            frames: Vec::new(),
        })
    }

    pub(crate) fn push_frames(&mut self, interleaved: &[f64]) -> Result<(), String> {
        if !interleaved.len().is_multiple_of(self.channels) {
            return Err("loudness meter received an incomplete frame".into());
        }
        let block_samples = self.block_frames * self.channels;
        let mut remaining = interleaved;
        while !remaining.is_empty() {
            if self.pending.is_empty() && remaining.len() >= block_samples {
                Self::process_block(
                    &mut self.analyzer,
                    self.channels,
                    self.sample_rate,
                    self.block_frames,
                    &mut self.blocks,
                    &mut self.frames,
                    &remaining[..block_samples],
                )?;
                remaining = &remaining[block_samples..];
            } else {
                let take = (block_samples - self.pending.len()).min(remaining.len());
                self.pending.extend_from_slice(&remaining[..take]);
                remaining = &remaining[take..];
                if self.pending.len() == block_samples {
                    Self::process_block(
                        &mut self.analyzer,
                        self.channels,
                        self.sample_rate,
                        self.block_frames,
                        &mut self.blocks,
                        &mut self.frames,
                        &self.pending,
                    )?;
                    self.pending.clear();
                }
            }
        }
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<MeterOutput, String> {
        let block_samples = self.block_frames * self.channels;
        self.pending.resize(block_samples, 0.0);
        Self::process_block(
            &mut self.analyzer,
            self.channels,
            self.sample_rate,
            self.block_frames,
            &mut self.blocks,
            &mut self.frames,
            &self.pending,
        )?;
        let integrated_lufs = self
            .analyzer
            .loudness_global()
            .map_err(|error| format!("integrated loudness measurement failed: {error}"))?;
        let loudness_range_lu = self
            .analyzer
            .loudness_range()
            .map_err(|error| format!("loudness range measurement failed: {error}"))?;
        let true_peak_db =
            max_true_peak_db(self.channels, |channel| self.analyzer.true_peak(channel))?;
        Ok(MeterOutput {
            loudness: LoudnessSummary {
                integrated_lufs,
                true_peak_db,
                loudness_range_lu,
            },
            frames: self.frames,
        })
    }

    fn process_block(
        analyzer: &mut EbuR128,
        channels: usize,
        sample_rate: u32,
        block_frames: usize,
        blocks: &mut u64,
        frames: &mut Vec<LoudnessFrame>,
        block: &[f64],
    ) -> Result<(), String> {
        analyzer
            .add_frames_f64(block)
            .map_err(|error| format!("loudness measurement failed: {error}"))?;
        let momentary = analyzer
            .loudness_momentary()
            .map_err(|error| format!("momentary loudness measurement failed: {error}"))?;
        let true_peak_db = max_true_peak_db(channels, |channel| analyzer.prev_true_peak(channel))?;
        let start_seconds =
            ((*blocks as f64 * block_frames as f64 / f64::from(sample_rate)) * 1_000_000.0).round()
                / 1_000_000.0;
        frames.push(LoudnessFrame {
            start_seconds,
            end_seconds: start_seconds + 0.1,
            momentary,
            true_peak_db,
        });
        *blocks += 1;
        Ok(())
    }
}

pub(crate) struct DecodedWav {
    metadata: riffra_host::WavMetadata,
    file: File,
    width: usize,
    frame_bytes: usize,
    remaining_frames: u64,
    byte_buffer: Vec<u8>,
    decoded: Vec<f64>,
}

impl DecodedWav {
    pub(crate) fn open(input: &Path) -> Result<Self, String> {
        let wav = validate_wav(input, &[])?;
        Self::from_metadata(input, wav)
    }

    fn from_metadata(input: &Path, wav: riffra_host::WavMetadata) -> Result<Self, String> {
        let mut file = File::open(input)
            .map_err(|error| format!("completed wav could not be opened: {error}"))?;
        file.seek(SeekFrom::Start(wav.data_offset as u64))
            .map_err(|error| format!("completed wav samples could not be located: {error}"))?;
        let width = usize::from(wav.bits_per_sample / 8);
        let frame_bytes = width * usize::from(wav.channels);
        Ok(Self {
            metadata: wav,
            file,
            width,
            frame_bytes,
            remaining_frames: wav.frame_count,
            byte_buffer: Vec::new(),
            decoded: Vec::new(),
        })
    }

    pub(crate) fn metadata(&self) -> riffra_host::WavMetadata {
        self.metadata
    }

    pub(crate) fn next_chunk(
        &mut self,
        cancelled: Option<&AtomicBool>,
        cancel_message: &str,
    ) -> Result<Option<&[f64]>, String> {
        if self.remaining_frames == 0 {
            return Ok(None);
        }
        check_cancelled(cancelled, cancel_message)?;
        let frames = self.remaining_frames.min(CHUNK_FRAMES as u64) as usize;
        let bytes = frames * self.frame_bytes;
        if self.byte_buffer.len() < bytes {
            self.byte_buffer.resize(bytes, 0);
        }
        self.file
            .read_exact(&mut self.byte_buffer[..bytes])
            .map_err(|error| format!("completed wav samples could not be read: {error}"))?;
        self.decoded.clear();
        for sample in self.byte_buffer[..bytes].chunks_exact(self.width) {
            self.decoded.push(crate::analysis::decode_sample(
                sample,
                self.metadata.format,
                self.metadata.bits_per_sample,
            )?);
        }
        self.remaining_frames -= frames as u64;
        Ok(Some(&self.decoded))
    }
}

pub(crate) struct FloatWavWriter {
    writer: BufWriter<File>,
    channels: usize,
    expected_frames: u64,
    written_frames: u64,
    scratch: Vec<u8>,
}

impl FloatWavWriter {
    pub(crate) fn create(
        path: &Path,
        channels: u16,
        sample_rate: u32,
        frame_count: u64,
    ) -> Result<Self, String> {
        let channels_usize = usize::from(channels);
        let frame_bytes = channels_usize
            .checked_mul(4)
            .ok_or("wav frame size overflows")?;
        let block_align =
            u16::try_from(frame_bytes).map_err(|_| "wav channel count is unsupported")?;
        let byte_rate = sample_rate
            .checked_mul(u32::from(block_align))
            .ok_or("wav byte rate overflows")?;
        let (data_len, riff_size) = frame_count
            .checked_mul(frame_bytes as u64)
            .and_then(|value| u32::try_from(value).ok())
            .and_then(|value| value.checked_add(36).map(|riff_size| (value, riff_size)))
            .ok_or("wav exceeds the RIFF size limit")?;
        let mut header = Vec::with_capacity(44);
        header.extend_from_slice(b"RIFF");
        header.extend_from_slice(&riff_size.to_le_bytes());
        header.extend_from_slice(b"WAVEfmt ");
        header.extend_from_slice(&16_u32.to_le_bytes());
        header.extend_from_slice(&3_u16.to_le_bytes());
        header.extend_from_slice(&channels.to_le_bytes());
        header.extend_from_slice(&sample_rate.to_le_bytes());
        header.extend_from_slice(&byte_rate.to_le_bytes());
        header.extend_from_slice(&block_align.to_le_bytes());
        header.extend_from_slice(&32_u16.to_le_bytes());
        header.extend_from_slice(b"data");
        header.extend_from_slice(&data_len.to_le_bytes());
        let file =
            File::create(path).map_err(|error| format!("wav could not be created: {error}"))?;
        let mut writer = BufWriter::new(file);
        writer
            .write_all(&header)
            .map_err(|error| format!("wav header could not be written: {error}"))?;
        Ok(Self {
            writer,
            channels: channels_usize,
            expected_frames: frame_count,
            written_frames: 0,
            scratch: Vec::new(),
        })
    }

    pub(crate) fn write_frames(&mut self, samples: &[f64]) -> Result<(), String> {
        if !samples.len().is_multiple_of(self.channels) {
            return Err("wav received an incomplete frame".into());
        }
        self.scratch.clear();
        self.scratch.reserve(samples.len() * 4);
        for &sample in samples {
            self.scratch
                .extend_from_slice(&(sample as f32).to_le_bytes());
        }
        self.writer
            .write_all(&self.scratch)
            .map_err(|error| format!("wav samples could not be written: {error}"))?;
        self.written_frames += (samples.len() / self.channels) as u64;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<(), String> {
        self.writer
            .flush()
            .map_err(|error| format!("wav could not be flushed: {error}"))?;
        if self.written_frames != self.expected_frames {
            return Err(format!(
                "wav frame count mismatch: expected {} got {}",
                self.expected_frames, self.written_frames
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn write_float_wav(path: &Path, sample_rate: u32, channels: u16, samples: &[f32]) {
    let frames = (samples.len() / usize::from(channels)) as u64;
    let mut writer = FloatWavWriter::create(path, channels, sample_rate, frames).unwrap();
    let samples: Vec<f64> = samples.iter().map(|&sample| f64::from(sample)).collect();
    writer.write_frames(&samples).unwrap();
    writer.finish().unwrap();
}

pub(crate) fn check_cancelled(cancelled: Option<&AtomicBool>, message: &str) -> Result<(), String> {
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err(message.into());
    }
    Ok(())
}

pub(crate) fn measure_wav_loudness(
    input: &Path,
    cancelled: Option<&AtomicBool>,
    cancel_message: &str,
) -> Result<LoudnessSummary, String> {
    let mut reader = DecodedWav::open(input)?;
    let metadata = reader.metadata();
    let mut meter = LoudnessMeter::new(u32::from(metadata.channels), metadata.sample_rate)?;
    while let Some(samples) = reader.next_chunk(cancelled, cancel_message)? {
        meter.push_frames(samples)?;
    }
    check_cancelled(cancelled, cancel_message)?;
    Ok(meter.finish()?.loudness)
}

fn measure_sections(
    sections: &mut [AnalysisSectionMeasurement],
    frames: &[LoudnessFrame],
    audio_duration: f64,
) -> Result<(), String> {
    if frames.is_empty() {
        return Err("loudness measurement did not emit section frames".into());
    }
    for section in sections {
        let blocks: Vec<_> = frames
            .iter()
            .filter(|frame| {
                frame.start_seconds < audio_duration
                    && frame.end_seconds - 0.4 >= section.start_seconds - 0.001
                    && frame.end_seconds <= section.end_seconds + 0.001
                    && frame.momentary > -70.0
            })
            .map(|frame| frame.momentary)
            .collect();
        let relative_gate = energy_mean(&blocks).map(|mean| mean - 10.0);
        let gated: Vec<_> = blocks
            .into_iter()
            .filter(|value| relative_gate.is_some_and(|gate| *value > gate))
            .collect();
        let mut peak: Option<RangePeak> = None;
        for frame in frames {
            let seconds = frame.start_seconds.max(0.0);
            if seconds >= section.start_seconds
                && seconds < section.end_seconds
                && frame.true_peak_db.is_finite()
                && peak
                    .as_ref()
                    .is_none_or(|peak| frame.true_peak_db > peak.db)
            {
                peak = Some(RangePeak {
                    db: frame.true_peak_db,
                    seconds,
                });
            }
        }
        section.loudness = Some(RangeLoudness {
            integrated_lufs: energy_mean(&gated),
            true_peak: peak,
        });
    }
    Ok(())
}

fn energy_mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| {
        10.0 * (values
            .iter()
            .map(|value| 10.0_f64.powf(value / 10.0))
            .sum::<f64>()
            / values.len() as f64)
            .log10()
    })
}

#[derive(Clone)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn new(sample_rate: u32, frequency: f64, high_pass: bool) -> Self {
        let omega = std::f64::consts::TAU * frequency / f64::from(sample_rate);
        let cosine = omega.cos();
        let alpha = omega.sin() / std::f64::consts::SQRT_2;
        let a0 = 1.0 + alpha;
        let b = if high_pass {
            [(1.0 + cosine) / 2.0, -(1.0 + cosine), (1.0 + cosine) / 2.0]
        } else {
            [(1.0 - cosine) / 2.0, 1.0 - cosine, (1.0 - cosine) / 2.0]
        };
        Self {
            b: b.map(|v| v / a0),
            a: [-2.0 * cosine / a0, (1.0 - alpha) / a0],
            z: [0.0; 2],
        }
    }

    fn process(&mut self, input: f64) -> f64 {
        let output = self.b[0] * input + self.z[0];
        self.z[0] = self.b[1] * input - self.a[0] * output + self.z[1];
        self.z[1] = self.b[2] * input - self.a[1] * output;
        output
    }
}

struct BandMeter {
    filters: Vec<[Biquad; 4]>,
    bounds: Vec<(usize, usize)>,
    boundaries: Vec<(u64, [f64; 3])>,
    next_boundary: usize,
    totals: [f64; 3],
    sample: u64,
}

impl BandMeter {
    fn new(sample_rate: u32, channels: u16, sections: &[AnalysisSectionMeasurement]) -> Self {
        let sample =
            |seconds: f64| (seconds * f64::from(sample_rate)).round() as u64 * u64::from(channels);
        let mut positions: Vec<_> = sections
            .iter()
            .flat_map(|section| [sample(section.start_seconds), sample(section.end_seconds)])
            .collect();
        positions.sort_unstable();
        positions.dedup();
        let bounds = sections
            .iter()
            .map(|section| {
                (
                    positions
                        .binary_search(&sample(section.start_seconds))
                        .expect("start boundary was collected"),
                    positions
                        .binary_search(&sample(section.end_seconds))
                        .expect("end boundary was collected"),
                )
            })
            .collect();
        Self {
            filters: vec![
                [
                    Biquad::new(sample_rate, 250.0, false),
                    Biquad::new(sample_rate, 250.0, true),
                    Biquad::new(sample_rate, 4000.0, false),
                    Biquad::new(sample_rate, 4000.0, true)
                ];
                usize::from(channels)
            ],
            bounds,
            boundaries: positions
                .into_iter()
                .map(|sample| (sample, [0.0; 3]))
                .collect(),
            next_boundary: 0,
            totals: [0.0; 3],
            sample: 0,
        }
    }

    fn push(&mut self, value: f64) {
        if self.bounds.is_empty() {
            return;
        }
        let channel = self.sample as usize % self.filters.len();
        self.capture_boundary();
        self.sample += 1;
        let [low, mid_high, mid_low, high] = &mut self.filters[channel];
        let values = [
            low.process(value),
            mid_low.process(mid_high.process(value)),
            high.process(value),
        ];
        for (sum, value) in self.totals.iter_mut().zip(values) {
            *sum += value * value;
        }
    }

    fn capture_boundary(&mut self) {
        if let Some((sample, sums)) = self.boundaries.get_mut(self.next_boundary)
            && *sample == self.sample
        {
            *sums = self.totals;
            self.next_boundary += 1;
        }
    }

    fn finish(mut self, sections: &mut [AnalysisSectionMeasurement]) {
        self.capture_boundary();
        for ((start, end), section) in self.bounds.into_iter().zip(sections) {
            let count = self.boundaries[end].0 - self.boundaries[start].0;
            let sums = std::array::from_fn::<_, 3, _>(|i| {
                self.boundaries[end].1[i] - self.boundaries[start].1[i]
            });
            let [low_db, mid_db, high_db] = sums
                .map(|sum| (sum > 0.0 && count > 0).then(|| 10.0 * (sum / count as f64).log10()));
            section.bands = BandLevels {
                low_db,
                mid_db,
                high_db,
            };
        }
    }
}

fn duration(wav: &riffra_host::WavMetadata) -> f64 {
    wav.data_len as f64
        / (f64::from(wav.channels)
            * f64::from(wav.bits_per_sample / 8)
            * f64::from(wav.sample_rate))
}

pub(crate) fn validate_wav(
    input: &Path,
    ranges: &[MeasurementRange],
) -> Result<riffra_host::WavMetadata, String> {
    let wav = riffra_host::read_wav_structure(input)?;
    if !matches!(wav.format, 1 | 3)
        || !matches!(wav.bits_per_sample, 8 | 16 | 24 | 32)
        || (wav.format == 3 && wav.bits_per_sample != 32)
    {
        return Err("completed wav sample format is unsupported".into());
    }
    if wav.channels == 0
        || wav.sample_rate == 0
        || wav.data_len == 0
        || !wav
            .data_len
            .is_multiple_of(usize::from(wav.channels) * usize::from(wav.bits_per_sample / 8))
    {
        return Err("wav must contain complete audio frames".into());
    }
    let duration = duration(&wav);
    for range in ranges {
        if !range.start_seconds.is_finite()
            || !range.end_seconds.is_finite()
            || range.start_seconds < 0.0
            || range.end_seconds <= range.start_seconds
            || range.end_seconds > duration
        {
            return Err(format!(
                "invalid measurement range {:?}: [{}, {}) for wav duration {duration}",
                range.name, range.start_seconds, range.end_seconds
            ));
        }
    }
    Ok(wav)
}

pub(crate) fn measure(
    input: &Path,
    ranges: &[MeasurementRange],
    cancelled: Option<&AtomicBool>,
) -> Result<AnalysisMeasuredSource, String> {
    const CANCEL_MESSAGE: &str = "audio measurement was cancelled";
    let wav = validate_wav(input, ranges)?;
    let sample_rate = wav.sample_rate;
    let duration_seconds = duration(&wav);
    let mut reader = DecodedWav::from_metadata(input, wav)?;
    let mut peak = 0.0_f64;
    let mut sections = ranges
        .iter()
        .map(|r| empty_section(r.name.clone(), r.start_seconds, r.end_seconds))
        .collect::<Vec<_>>();
    let mut bands = BandMeter::new(wav.sample_rate, wav.channels, &sections);
    let mut meter_result = LoudnessMeter::new(u32::from(wav.channels), sample_rate);
    while let Some(samples) = reader.next_chunk(cancelled, CANCEL_MESSAGE)? {
        for &value in samples {
            peak = peak.max(value.abs());
            bands.push(value);
        }
        let push_result = match meter_result.as_mut() {
            Ok(meter) => meter.push_frames(samples),
            Err(_) => Ok(()),
        };
        if let Err(error) = push_result {
            meter_result = Err(error);
        }
    }
    bands.finish(&mut sections);
    check_cancelled(cancelled, CANCEL_MESSAGE)?;
    let sample_peak_dbfs = (peak > 0.0).then(|| 20.0 * peak.log10());
    let (loudness, section_loudness_state) = match meter_result.and_then(LoudnessMeter::finish) {
        Ok(output) => {
            let loudness = match output.loudness.to_measurement() {
                Ok(measurement) => LoudnessReadout::Measured { measurement },
                Err(reason) => LoudnessReadout::Unavailable { reason },
            };
            let section_loudness_state = if sections.is_empty() {
                MeasurementState::Measured
            } else {
                match measure_sections(&mut sections, &output.frames, duration_seconds) {
                    Ok(()) => MeasurementState::Measured,
                    Err(reason) => MeasurementState::Unavailable { reason },
                }
            };
            (loudness, section_loudness_state)
        }
        Err(reason) => {
            let section_loudness_state = if sections.is_empty() {
                MeasurementState::Measured
            } else {
                MeasurementState::Unavailable {
                    reason: reason.clone(),
                }
            };
            (
                LoudnessReadout::Unavailable { reason },
                section_loudness_state,
            )
        }
    };
    Ok(AnalysisMeasuredSource {
        path: input.to_string_lossy().into_owned(),
        track_id: None,
        track_name: None,
        sample_rate,
        duration_seconds,
        sample_peak_dbfs,
        loudness,
        section_loudness_state,
        sections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn sections_apply_gates_and_select_earliest_peak_frame() {
        // Arrange
        let mut sections = vec![
            empty_section(Some("First".into()), 0.0, 1.0),
            empty_section(Some("Second".into()), 1.0, 2.0),
            empty_section(Some("Silent".into()), 2.0, 3.0),
            empty_section(Some("Short".into()), 3.0, 3.2),
        ];
        let mut frames = Vec::new();
        for index in 0..32 {
            let interval = f64::from(index + 1);
            let momentary = if interval >= 31.0 {
                -10.0
            } else if interval >= 21.0 {
                if index % 2 == 0 {
                    f64::NAN
                } else {
                    f64::NEG_INFINITY
                }
            } else if interval == 5.0 {
                -80.0
            } else if interval == 6.0 {
                -65.0
            } else if interval <= 10.0 {
                -20.0
            } else {
                -40.0
            };
            let true_peak_db = if interval >= 31.0 {
                -2.0
            } else if interval >= 21.0 {
                f64::NEG_INFINITY
            } else if matches!(interval, 11.0 | 15.0 | 16.0) {
                -1.0
            } else {
                -10.0
            };
            let start_seconds = f64::from(index) / 10.0;
            frames.push(LoudnessFrame {
                start_seconds,
                end_seconds: start_seconds + 0.1,
                momentary,
                true_peak_db,
            });
        }
        frames.push(LoudnessFrame {
            start_seconds: 3.2,
            end_seconds: 3.3,
            momentary: 0.0,
            true_peak_db: 0.0,
        });

        // Act
        measure_sections(&mut sections, &frames, 3.2).unwrap();

        // Assert
        let first = sections[0].loudness.as_ref().unwrap();
        let second = sections[1].loudness.as_ref().unwrap();
        assert!((first.integrated_lufs.unwrap() + 20.0).abs() < 0.001);
        assert!((second.integrated_lufs.unwrap() + 40.0).abs() < 0.001);
        let peak = second.true_peak.as_ref().unwrap();
        assert_eq!(peak.db, -1.0);
        assert!((peak.seconds - 1.0).abs() < 1.0e-9);
        let silent = sections[2].loudness.as_ref().unwrap();
        assert_eq!(silent.integrated_lufs, None);
        assert!(silent.true_peak.is_none());
        let short = sections[3].loudness.as_ref().unwrap();
        assert_eq!(short.integrated_lufs, None);
        assert_eq!(short.true_peak.as_ref().unwrap().db, -2.0);
        assert!((short.true_peak.as_ref().unwrap().seconds - 3.0).abs() < 1.0e-9);
        assert!(measure_sections(&mut sections, &[], 3.2).is_err());
    }

    #[test]
    fn measures_reference_tone_and_section_loudness() {
        // Arrange
        let path = std::env::temp_dir().join(format!(
            "riffra-measure-tone-{}.wav",
            riffra_core::new_instance_id()
        ));
        let sample_rate = 48_000_u32;
        let frames = sample_rate as usize * 4;
        let mut samples = Vec::with_capacity(frames * 2);
        for frame in 0..frames {
            let value = (f64::from(frame as u32) * 1000.0 * std::f64::consts::TAU
                / f64::from(sample_rate))
            .sin() as f32
                * 0.5;
            samples.push(value);
            samples.push(value);
        }
        write_float_wav(&path, sample_rate, 2, &samples);
        let ranges = [
            MeasurementRange {
                name: Some("First".into()),
                start_seconds: 0.0,
                end_seconds: 2.0,
            },
            MeasurementRange {
                name: Some("Second".into()),
                start_seconds: 2.0,
                end_seconds: 4.0,
            },
        ];

        // Act
        let measured = measure(&path, &ranges, None).unwrap();

        // Assert
        assert_eq!(measured.sample_rate, sample_rate);
        assert!((measured.duration_seconds - 4.0).abs() < 1.0e-9);
        assert!((measured.sample_peak_dbfs.unwrap() - 20.0 * 0.5_f64.log10()).abs() < 0.0001);
        let LoudnessReadout::Measured { measurement } = &measured.loudness else {
            panic!("reference tone loudness must be measured");
        };
        assert!((measurement.integrated_lufs + 6.04).abs() < 0.1);
        assert!((measurement.true_peak_db + 6.02).abs() < 0.1);
        assert!(measurement.loudness_range_lu.abs() < 0.1);
        assert!(matches!(
            measured.section_loudness_state,
            MeasurementState::Measured
        ));
        for section in &measured.sections {
            let loudness = section.loudness.as_ref().unwrap();
            assert!((loudness.integrated_lufs.unwrap() + 6.04).abs() < 0.15);
            let peak = loudness.true_peak.as_ref().unwrap();
            assert!((peak.db + 6.02).abs() < 0.1);
            assert!(peak.seconds >= section.start_seconds && peak.seconds < section.end_seconds);
            let bands = &section.bands;
            assert!(bands.mid_db.unwrap() > bands.low_db.unwrap());
            assert!(bands.mid_db.unwrap() > bands.high_db.unwrap());
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn reports_silence_and_rejects_invalid_ranges_or_cancellation() {
        // Arrange
        let path = std::env::temp_dir().join(format!(
            "riffra-measure-silence-{}.wav",
            riffra_core::new_instance_id()
        ));
        write_float_wav(&path, 48_000, 1, &vec![0.0; 48_000]);
        let bytes = fs::read(&path).unwrap();
        let ranges = [MeasurementRange {
            name: Some("Silent".into()),
            start_seconds: 0.0,
            end_seconds: 1.0,
        }];

        // Act
        let measured = measure(&path, &ranges, None).unwrap();

        // Assert
        assert_eq!(measured.sample_peak_dbfs, None);
        let LoudnessReadout::Unavailable { reason } = &measured.loudness else {
            panic!("silent loudness must be unavailable");
        };
        assert!(reason.contains("integrated_lufs"));
        assert!(matches!(
            measured.section_loudness_state,
            MeasurementState::Measured
        ));
        let section_loudness = measured.sections[0].loudness.as_ref().unwrap();
        assert_eq!(section_loudness.integrated_lufs, None);
        assert!(section_loudness.true_peak.is_none());
        assert_eq!(
            [
                measured.sections[0].bands.low_db,
                measured.sections[0].bands.mid_db,
                measured.sections[0].bands.high_db,
            ],
            [None; 3]
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);

        // Act
        let invalid_ranges_rejected = [
            (0.0, 1.01),
            (-0.1, 0.5),
            (0.5, 0.5),
            (f64::NAN, 0.5),
            (0.0, f64::INFINITY),
        ]
        .into_iter()
        .all(|(start, end)| {
            let range = MeasurementRange {
                name: None,
                start_seconds: start,
                end_seconds: end,
            };
            validate_wav(&path, &[range]).is_err()
        });
        let cancelled = AtomicBool::new(true);
        let cancelled_error = measure(&path, &ranges, Some(&cancelled)).unwrap_err();

        // Assert
        assert!(invalid_ranges_rejected);
        assert!(cancelled_error.contains("cancelled"));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn bands_separate_low_and_high_tones_and_preserve_silence() {
        for (frequency, dominant) in [(100.0, 0), (8000.0, 2), (0.0, 0)] {
            // Arrange
            let mut sections = vec![
                empty_section(Some("Tone".into()), 0.0, 2.0),
                empty_section(None, 1.0, 2.0),
                empty_section(None, 0.5, 1.5),
                empty_section(None, 0.0, 2.0),
            ];
            let mut meter = BandMeter::new(48000, 2, &sections);

            // Act
            for i in 0..96000 {
                let value =
                    (f64::from(i) * frequency * std::f64::consts::TAU / 48000.0).sin() * 0.5;
                meter.push(value);
                meter.push(0.0);
            }
            meter.finish(&mut sections);

            // Assert
            assert_eq!(
                serde_json::to_value(&sections[0].bands).unwrap(),
                serde_json::to_value(&sections[3].bands).unwrap()
            );
            for section in &sections[1..3] {
                if frequency != 0.0 {
                    let values = [
                        section.bands.low_db,
                        section.bands.mid_db,
                        section.bands.high_db,
                    ];
                    let full = &sections[0].bands;
                    let full = [full.low_db, full.mid_db, full.high_db];
                    assert!((values[dominant].unwrap() - full[dominant].unwrap()).abs() < 0.1);
                } else {
                    assert!(section.bands.low_db.is_none());
                }
            }
            let bands = &sections[0].bands;
            let levels = [bands.low_db, bands.mid_db, bands.high_db];
            if frequency == 0.0 {
                assert_eq!(levels, [None; 3]);
            } else {
                assert!(
                    levels
                        .iter()
                        .enumerate()
                        .all(|(i, level)| i == dominant
                            || level.unwrap() < levels[dominant].unwrap())
                );
                // A sine on one of two channels has mean-square amplitude A²/4.
                assert!(
                    (levels[dominant].unwrap() - 10.0 * (0.5_f64.powi(2) / 4.0).log10()).abs()
                        < 0.7
                );
            }
        }
    }
}
