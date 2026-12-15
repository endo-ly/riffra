pub(crate) mod ffmpeg;
pub(crate) mod levels;
pub(crate) mod measurement;

use crate::api::output::AudioAnalysis;
use std::{
    fs,
    io::{self, Read, Seek},
    path::Path,
};

pub(crate) struct MeasurementSource {
    pub(crate) path: std::path::PathBuf,
    pub(crate) track_id: Option<riffra_core::TrackId>,
    pub(crate) track_name: Option<String>,
}

pub(crate) fn measurement_sources(
    data_root: &Path,
    params: &crate::api::params::AnalysisMeasureParams,
) -> Result<Vec<MeasurementSource>, String> {
    if params.ranges.is_empty() {
        return Err("analysis.measure requires at least one range".into());
    }
    let sources = match (&params.render_id, &params.paths) {
        (Some(id), None) => crate::render::resolve_measurement_sources(data_root, id)?,
        (None, Some(paths)) if !paths.is_empty() => paths
            .iter()
            .map(|path| MeasurementSource {
                path: path.into(),
                track_id: None,
                track_name: None,
            })
            .collect(),
        _ => {
            return Err(
                "analysis.measure requires exactly one of renderId or nonempty paths".into(),
            );
        }
    };
    if sources.is_empty() {
        return Err("render contains no wav files".into());
    }
    for source in &sources {
        measurement::validate_wav(&source.path, &params.ranges)
            .map_err(|e| format!("{}: {e}", source.path.display()))?;
    }
    Ok(sources)
}

pub(crate) fn measure_sources(
    sources: Vec<MeasurementSource>,
    params: crate::api::params::AnalysisMeasureParams,
    cancelled: &std::sync::atomic::AtomicBool,
    mut progress: impl FnMut(f32, String),
) -> Result<crate::api::output::AnalysisMeasureResult, String> {
    let total = sources.len();
    let mut measured = Vec::with_capacity(total);
    for (index, source) in sources.into_iter().enumerate() {
        progress(
            index as f32 / total as f32,
            format!(
                "measuring file {}/{}: {}",
                index + 1,
                total,
                source.path.display()
            ),
        );
        let mut result = measurement::measure(&source.path, &params.ranges, Some(cancelled))
            .map_err(|e| format!("measurement failed for {}: {e}", source.path.display()))?;
        result.track_id = source.track_id;
        result.track_name = source.track_name;
        measured.push(result);
        progress(
            (index + 1) as f32 / total as f32,
            format!("measured {}/{} files", index + 1, total),
        );
    }
    Ok(crate::api::output::AnalysisMeasureResult {
        source_render_id: params.render_id,
        sources: measured,
    })
}

const WAVEFORM_BINS: usize = 128;

/// Frames decoded per read of the WAV payload.
const CHUNK_FRAMES: usize = 8192;

/// Most samples the spectral peak is computed from.
const SPECTRUM_SAMPLES: usize = 4096;

pub fn analyze(path: &Path) -> Result<AudioAnalysis, String> {
    if !path.is_file() {
        return Err(format!("Audio file does not exist: {}", path.display()));
    }
    if path.extension().and_then(|extension| extension.to_str()) != Some("wav") {
        return Err("Only WAV files can be analyzed.".into());
    }
    let wav = riffra_host::read_wav_structure(path)?;
    if !matches!(wav.format, 1 | 3) || !matches!(wav.bits_per_sample, 8 | 16 | 24 | 32) {
        return Err("WAV must be PCM or 32-bit float with 8/16/24/32-bit samples.".into());
    }
    if wav.format == 3 && wav.bits_per_sample != 32 {
        return Err("Float WAV analysis requires 32-bit samples.".into());
    }
    let bytes_per_sample = usize::from(wav.bits_per_sample / 8);
    let frame_bytes = bytes_per_sample * usize::from(wav.channels);
    let frames = wav.data_len / frame_bytes;
    if frames == 0 {
        return Err("WAV contains no complete audio frames.".into());
    }
    let mut file =
        fs::File::open(path).map_err(|error| format!("Audio file could not be read: {error}"))?;
    file.seek(io::SeekFrom::Start(wav.data_offset as u64))
        .map_err(|error| format!("Audio file could not be read: {error}"))?;
    let mut reader = io::BufReader::new(file);
    let mut peak = 0.0_f64;
    let mut clipping_samples = 0_u64;
    let mut sum_mono_sq = 0.0_f64;
    let mut zero_crossings = 0_u64;
    let mut previous_mono = 0.0_f64;
    let mut left_sq = 0.0_f64;
    let mut right_sq = 0.0_f64;
    let mut left_right = 0.0_f64;
    let mut waveform_sum = vec![0.0_f64; WAVEFORM_BINS];
    let mut waveform_count = vec![0_u64; WAVEFORM_BINS];
    let mut spectral_samples = Vec::with_capacity(frames.min(SPECTRUM_SAMPLES));
    let mut chunk = vec![0_u8; frame_bytes * CHUNK_FRAMES];

    let mut frame = 0_usize;
    while frame < frames {
        let batch = (frames - frame).min(CHUNK_FRAMES);
        let bytes = &mut chunk[..batch * frame_bytes];
        reader
            .read_exact(bytes)
            .map_err(|error| format!("Audio file could not be read: {error}"))?;
        for frame_start in (0..bytes.len()).step_by(frame_bytes) {
            let mut mono = 0.0_f64;
            let mut left = 0.0_f64;
            let mut right = 0.0_f64;
            for channel in 0..usize::from(wav.channels) {
                let offset = frame_start + channel * bytes_per_sample;
                let sample = decode_sample(
                    &bytes[offset..offset + bytes_per_sample],
                    wav.format,
                    wav.bits_per_sample,
                )?;
                peak = peak.max(sample.abs());
                if sample.abs() >= 0.999 {
                    clipping_samples += 1;
                }
                mono += sample;
                if channel == 0 {
                    left = sample;
                } else if channel == 1 {
                    right = sample;
                }
            }
            mono /= f64::from(wav.channels);
            sum_mono_sq += mono * mono;
            if frame > 0
                && ((previous_mono <= 0.0 && mono > 0.0) || (previous_mono >= 0.0 && mono < 0.0))
            {
                zero_crossings += 1;
            }
            previous_mono = mono;
            let waveform_bin = frame * WAVEFORM_BINS / frames;
            waveform_sum[waveform_bin] += mono.abs();
            waveform_count[waveform_bin] += 1;
            if wav.channels >= 2 {
                left_sq += left * left;
                right_sq += right * right;
                left_right += left * right;
            }
            if spectral_samples.len() < SPECTRUM_SAMPLES {
                spectral_samples.push(mono);
            }
            frame += 1;
        }
    }

    let rms = (sum_mono_sq / frames as f64).sqrt();
    let phase_correlation = if wav.channels >= 2 && left_sq > 0.0 && right_sq > 0.0 {
        Some((left_right / (left_sq * right_sq).sqrt()).clamp(-1.0, 1.0))
    } else {
        None
    };
    let waveform = waveform_sum
        .into_iter()
        .zip(waveform_count)
        .map(|(sum, count)| if count == 0 { 0.0 } else { sum / count as f64 })
        .collect::<Vec<_>>();
    let waveform_peak = waveform.iter().copied().fold(0.0_f64, f64::max);
    let waveform = if waveform_peak > 0.0 {
        waveform
            .into_iter()
            .map(|value| (value / waveform_peak).clamp(0.0, 1.0))
            .collect()
    } else {
        waveform
    };
    Ok(AudioAnalysis {
        path: path.to_string_lossy().into_owned(),
        sample_rate: wav.sample_rate,
        channels: wav.channels,
        bits_per_sample: wav.bits_per_sample,
        samples: frames as u64,
        duration_ms: frames as u64 * 1000 / u64::from(wav.sample_rate),
        peak_db: linear_to_db(peak),
        true_peak_db: linear_to_db(peak),
        rms_db: linear_to_db(rms),
        clipping_samples,
        dynamic_range_db: (linear_to_db(peak) - linear_to_db(rms)).max(0.0),
        zero_crossings,
        phase_correlation,
        spectrum_peak_hz: spectrum_peak(&spectral_samples, wav.sample_rate),
        waveform,
    })
}

pub(crate) fn decode_sample(bytes: &[u8], format: u16, bits: u16) -> Result<f64, String> {
    let sample = if format == 3 {
        f32::from_le_bytes(bytes.try_into().map_err(|_| "Invalid float sample.")?) as f64
    } else {
        match bits {
            8 => (f64::from(bytes[0]) - 128.0) / 128.0,
            16 => {
                f64::from(i16::from_le_bytes(
                    bytes.try_into().map_err(|_| "Invalid 16-bit sample.")?,
                )) / 32768.0
            }
            24 => {
                let raw =
                    i32::from(bytes[0]) | (i32::from(bytes[1]) << 8) | (i32::from(bytes[2]) << 16);
                let signed = if raw & 0x0080_0000 != 0 {
                    raw | !0x00FF_FFFF
                } else {
                    raw
                };
                f64::from(signed) / 8_388_608.0
            }
            32 => {
                f64::from(i32::from_le_bytes(
                    bytes.try_into().map_err(|_| "Invalid 32-bit sample.")?,
                )) / 2_147_483_648.0
            }
            _ => return Err("Unsupported WAV sample width.".into()),
        }
    };
    if !sample.is_finite() {
        return Err("wav contains a non-finite sample".into());
    }
    Ok(sample)
}

fn spectrum_peak(samples: &[f64], sample_rate: u32) -> Option<f64> {
    if samples.len() < 4 {
        return None;
    }
    let mut real = vec![0.0_f64; samples.len().next_power_of_two()];
    real[..samples.len()].copy_from_slice(samples);
    let mut imaginary = vec![0.0_f64; real.len()];
    fft(&mut real, &mut imaginary);
    let size = real.len();
    let bins = (samples.len() / 2).min(256);
    let mut best_bin = 0;
    let mut best_magnitude = 0.0_f64;
    for bin in 1..=bins {
        let magnitude = real[bin] * real[bin] + imaginary[bin] * imaginary[bin];
        if magnitude > best_magnitude {
            best_magnitude = magnitude;
            best_bin = bin;
        }
    }
    (best_bin > 0).then(|| best_bin as f64 * f64::from(sample_rate) / size as f64)
}

/// Transforms the real and imaginary parts in place with an iterative radix-2 FFT.
fn fft(real: &mut [f64], imaginary: &mut [f64]) {
    let size = real.len();
    let mut reversed = 0;
    for index in 1..size {
        let mut bit = size >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed |= bit;
        if index < reversed {
            real.swap(index, reversed);
            imaginary.swap(index, reversed);
        }
    }
    let mut length = 2;
    while length <= size {
        let half = length / 2;
        let step = -2.0 * std::f64::consts::PI / length as f64;
        for start in (0..size).step_by(length) {
            for offset in 0..half {
                let (sin, cos) = (step * offset as f64).sin_cos();
                let even = start + offset;
                let odd = even + half;
                let odd_real = real[odd] * cos - imaginary[odd] * sin;
                let odd_imaginary = real[odd] * sin + imaginary[odd] * cos;
                real[odd] = real[even] - odd_real;
                imaginary[odd] = imaginary[even] - odd_imaginary;
                real[even] += odd_real;
                imaginary[even] += odd_imaginary;
            }
        }
        length <<= 1;
    }
}

fn linear_to_db(value: f64) -> f64 {
    if value <= 1.0e-12 {
        -120.0
    } else {
        20.0 * value.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn analyzes_pcm_wave_metrics() {
        let sample_rate = 44_100_u32;
        let samples = 4_410_u32;
        let mut data = Vec::new();
        for index in 0..samples {
            let value = (2.0 * PI * 440.0 * f64::from(index) / f64::from(sample_rate)).sin();
            data.extend_from_slice(&((value * 32767.0) as i16).to_le_bytes());
        }
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36_u32 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);

        let root = std::env::temp_dir().join("riffra-analysis-test.wav");
        fs::write(&root, wav).unwrap();
        let result = analyze(&root).unwrap();
        assert_eq!(result.sample_rate, sample_rate);
        assert_eq!(result.samples, u64::from(samples));
        assert!(result.peak_db > -1.0);
        let spectrum_peak_hz = result
            .spectrum_peak_hz
            .expect("a periodic signal has a spectral peak");
        assert!(
            (spectrum_peak_hz - 440.0).abs() < 10.0,
            "spectral peak {spectrum_peak_hz} Hz is not the 440 Hz tone"
        );
        assert_eq!(result.waveform.len(), WAVEFORM_BINS);
        let _ = fs::remove_file(root);
    }
}
