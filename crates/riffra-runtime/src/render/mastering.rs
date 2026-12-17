//! Cancellable integrated-loudness mastering of the native float WAV.
//!
//! Mastering combines fixed input gain with oversampled peak limiting, then
//! verifies integrated loudness and true peak before replacing the output.

mod dsp;

use super::sections::SectionPlan;
use crate::analysis::measurement::{
    DecodedWav, FloatWavWriter, LoudnessMeter, check_cancelled, measure_wav_loudness,
};
use dsp::MasteringPipeline;
use riffra_api::output::{AudioMeasurements, LoudnessReadout, MasteringDeviation, MasteringReport};
use riffra_core::LoudnessMastering;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

const MASTER_CANCEL_MESSAGE: &str = "audio processing was cancelled";

struct TemporaryDirectory(PathBuf);

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::error!(%error, "mastering temporary files could not be removed");
        }
    }
}

enum MasteringPass {
    Limited { true_peak_db: f64 },
    GainOnly,
}

fn write_measured(
    samples: &mut Vec<f64>,
    writer: &mut FloatWavWriter,
    meter: &mut LoudnessMeter,
) -> Result<(), String> {
    if samples.is_empty() {
        return Ok(());
    }
    for sample in samples.iter_mut() {
        *sample = f64::from(*sample as f32);
    }
    writer.write_frames(samples)?;
    meter.push_frames(samples)?;
    samples.clear();
    Ok(())
}

fn process_wav(
    input: &Path,
    output_path: &Path,
    gain_db: f64,
    pass: MasteringPass,
    sample_rate: u32,
    cancelled: Option<&AtomicBool>,
) -> Result<riffra_api::output::LoudnessMeasurement, String> {
    let gain = 10.0_f64.powf(gain_db / 20.0);
    let mut reader = DecodedWav::open(input)?;
    let metadata = reader.metadata();
    if metadata.sample_rate != sample_rate {
        return Err("mastering input sample rate differs from render plan".into());
    }
    let channels = usize::from(metadata.channels);
    let mut writer = FloatWavWriter::create(
        output_path,
        metadata.channels,
        metadata.sample_rate,
        metadata.frame_count,
    )?;
    let mut meter = LoudnessMeter::new(u32::from(metadata.channels), sample_rate)?;
    let mut pipeline = match pass {
        MasteringPass::Limited { true_peak_db } => Some(MasteringPipeline::new(
            channels,
            sample_rate,
            10.0_f64.powf(true_peak_db / 20.0),
        )?),
        MasteringPass::GainOnly => None,
    };
    let mut scaled = Vec::new();
    let mut processed = Vec::new();
    while let Some(samples) = reader.next_chunk(cancelled, MASTER_CANCEL_MESSAGE)? {
        processed.clear();
        match pipeline.as_mut() {
            Some(pipeline) => {
                scaled.clear();
                scaled.extend(samples.iter().map(|sample| sample * gain));
                pipeline.push(&scaled, &mut processed);
            }
            None => processed.extend(samples.iter().map(|sample| sample * gain)),
        }
        write_measured(&mut processed, &mut writer, &mut meter)?;
    }
    check_cancelled(cancelled, MASTER_CANCEL_MESSAGE)?;
    if let Some(pipeline) = pipeline.as_mut() {
        pipeline.flush(&mut processed);
        write_measured(&mut processed, &mut writer, &mut meter)?;
    }
    writer.finish()?;
    check_cancelled(cancelled, MASTER_CANCEL_MESSAGE)?;
    meter.finish()?.loudness.to_measurement()
}

pub(super) fn master(
    input: &Path,
    target: &LoudnessMastering,
    sample_rate: u32,
    cancelled: Option<&AtomicBool>,
) -> Result<MasteringReport, String> {
    check_cancelled(cancelled, MASTER_CANCEL_MESSAGE)?;
    let input_summary = measure_wav_loudness(input, cancelled, MASTER_CANCEL_MESSAGE)?;
    if !input_summary.integrated_lufs.is_finite() {
        return Err(format!(
            "rendered audio is silent, so it cannot be mastered to {} lufs",
            target.integrated_lufs
        ));
    }
    let input_measurement = input_summary.to_measurement()?;
    let directory = input
        .parent()
        .ok_or("mastering input has no parent directory")?
        .join(format!("mastering-{}", riffra_core::new_instance_id()));
    fs::create_dir(&directory)
        .map_err(|error| format!("mastering temporary directory could not be created: {error}"))?;
    let temporary = TemporaryDirectory(directory);
    let normalized = temporary.0.join("normalized.wav");
    let corrected = temporary.0.join("corrected.wav");
    let mut gain_db = target.integrated_lufs - input_measurement.integrated_lufs;
    for _ in 0..8 {
        check_cancelled(cancelled, MASTER_CANCEL_MESSAGE)?;
        let mut output = process_wav(
            input,
            &normalized,
            gain_db,
            MasteringPass::Limited {
                true_peak_db: target.true_peak_db,
            },
            sample_rate,
            cancelled,
        )?;
        let mut final_path = normalized.as_path();
        let mut correction_db = 0.0;
        if output.true_peak_db >= target.true_peak_db {
            correction_db = output.true_peak_db - target.true_peak_db + 0.01;
            output = process_wav(
                &normalized,
                &corrected,
                -correction_db,
                MasteringPass::GainOnly,
                sample_rate,
                cancelled,
            )?;
            final_path = &corrected;
        }
        let deviation = output.integrated_lufs - target.integrated_lufs;
        if deviation.abs() <= 0.5 && output.true_peak_db <= target.true_peak_db {
            riffra_host::replace_file(final_path, input)
                .map_err(|error| format!("mastered wav could not be saved: {error}"))?;
            return Ok(MasteringReport {
                target: target.clone(),
                input: input_measurement,
                deviation: MasteringDeviation {
                    integrated_lufs: deviation,
                    true_peak_db: output.true_peak_db - target.true_peak_db,
                    loudness_range_lu: target
                        .loudness_range_lu
                        .map(|target| output.loudness_range_lu - target),
                },
                normalization_type: "limited".into(),
                true_peak_correction_db: correction_db,
            });
        }
        if output.true_peak_db > target.true_peak_db {
            break;
        }
        gain_db -= deviation;
    }
    Err(format!(
        "master target not reached: target {} lufs / {} dbtp",
        target.integrated_lufs, target.true_peak_db
    ))
}

pub(super) fn measure_output(
    input: &Path,
    sample_rate: u32,
    mastering: Option<&MasteringReport>,
    target: Option<&LoudnessMastering>,
    section_plan: &SectionPlan<'_>,
    cancelled: Option<&AtomicBool>,
) -> Result<(AudioMeasurements, Vec<String>), String> {
    let ranges =
        section_plan
            .ranges
            .iter()
            .map(|s| riffra_api::params::MeasurementRange {
                name: s.name.clone(),
                start_seconds: s.start_seconds,
                end_seconds: s.end_seconds,
            })
            .chain(section_plan.score_sections.iter().map(|s| {
                riffra_api::params::MeasurementRange {
                    name: Some(s.name.clone()),
                    start_seconds: s.start_seconds,
                    end_seconds: s.end_seconds,
                }
            }))
            .collect::<Vec<_>>();
    let measured = crate::analysis::measurement::measure(input, &ranges, cancelled)?;
    if measured.sample_rate != sample_rate {
        return Err("completed wav sample rate differs from render plan".into());
    }
    let riffra_api::output::AnalysisMeasuredSource {
        sample_peak_dbfs,
        loudness,
        section_loudness_state,
        sections: measured_sections,
        ..
    } = measured;
    if target.is_some()
        && let LoudnessReadout::Unavailable { reason } = &loudness
    {
        return Err(format!(
            "mastered wav final loudness measurement failed: {reason}"
        ));
    }
    let origin = section_plan
        .timebase
        .ticks_to_seconds(section_plan.start_tick);
    let mut measured = measured_sections.into_iter();
    let mut sections = section_plan.ranges.clone();
    for section in &mut sections {
        let Some(measured) = measured.next() else {
            break;
        };
        section.bands = measured.bands;
        section.loudness = match measured.loudness {
            Some(l) => Some(riffra_api::output::SectionLoudness {
                integrated_lufs: l.integrated_lufs,
                true_peak: match l.true_peak {
                    Some(p) => Some(riffra_api::output::SectionPeak {
                        db: p.db,
                        seconds: p.seconds,
                        position: section_plan
                            .timebase
                            .tick_to_musical_position(
                                section_plan.timebase.seconds_to_ticks(origin + p.seconds),
                            )
                            .map_err(|error| error.to_string())?,
                    }),
                    None => None,
                },
            }),
            None => None,
        };
    }
    let mut score_sections = section_plan.score_sections.clone();
    for section in &mut score_sections {
        let Some(measured) = measured.next() else {
            break;
        };
        section.bands = measured.bands;
        section.loudness = match measured.loudness {
            Some(l) => Some(riffra_api::output::SectionLoudness {
                integrated_lufs: l.integrated_lufs,
                true_peak: match l.true_peak {
                    Some(p) => Some(riffra_api::output::SectionPeak {
                        db: p.db,
                        seconds: p.seconds,
                        position: section_plan
                            .timebase
                            .tick_to_musical_position(
                                section_plan.timebase.seconds_to_ticks(origin + p.seconds),
                            )
                            .map_err(|error| error.to_string())?,
                    }),
                    None => None,
                },
            }),
            None => None,
        };
    }
    let mut warnings = Vec::new();
    if sample_peak_dbfs.is_some_and(|peak| peak > 0.0) {
        warnings.push("sample peak exceeds 0 dbfs".into());
    }
    if let LoudnessReadout::Measured { measurement } = &loudness {
        if mastering.is_some_and(|report| report.true_peak_correction_db > 0.0) {
            warnings.push("true peak measurement required output gain correction".into());
        }
        if let Some(target) = target {
            if measurement.true_peak_db > target.true_peak_db {
                warnings.push("true peak exceeds the configured ceiling".into());
            }
            if (measurement.integrated_lufs - target.integrated_lufs).abs() > 0.5 {
                warnings.push(
                    "integrated loudness differs from the target by more than 0.5 lufs".into(),
                );
            }
            if target
                .loudness_range_lu
                .is_some_and(|target| measurement.loudness_range_lu > target + 0.5)
            {
                warnings.push("loudness range exceeds the target by more than 0.5 lu".into());
            }
        }
    }
    Ok((
        AudioMeasurements {
            sample_peak_dbfs,
            section_loudness_state,
            loudness,
            sections,
            score_sections,
        },
        warnings,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::measurement::write_float_wav;

    fn segment_mean_square(
        path: &Path,
        sample_rate: u32,
        start_second: usize,
        seconds: usize,
    ) -> f64 {
        let wav = riffra_host::read_wav_structure(path).unwrap();
        use std::io::{Read, Seek, SeekFrom};
        let width = usize::from(wav.bits_per_sample / 8);
        let mut file = fs::File::open(path).unwrap();
        file.seek(SeekFrom::Start(
            wav.data_offset as u64 + u64::from(sample_rate) * start_second as u64 * width as u64,
        ))
        .unwrap();
        let count = sample_rate as usize * seconds * width;
        let mut chunk = vec![0_u8; count];
        file.read_exact(&mut chunk).unwrap();
        let sum: f64 = chunk
            .chunks_exact(width)
            .map(|raw| {
                let sample: f64 =
                    crate::analysis::decode_sample(raw, wav.format, wav.bits_per_sample).unwrap();
                sample * sample
            })
            .sum();
        sum / (chunk.len() / width) as f64
    }

    #[test]
    fn measures_float_samples_above_full_scale_and_reports_loudness_availability() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-output-measurement-{}",
            riffra_core::new_instance_id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("output.wav");
        let sample_rate = 48_000_u32;
        let timebase = riffra_core::ProjectTimebase::default();
        let sections = SectionPlan::new(&[], None, &timebase, 0, 7680, 4.0).unwrap();
        let frames = sample_rate * 4;
        let mut samples = Vec::new();
        for frame in 0..frames {
            let sample = if frame == sample_rate {
                1.25_f32
            } else {
                (f64::from(frame) * 440.0 * std::f64::consts::TAU / f64::from(sample_rate)).sin()
                    as f32
                    * 0.25
            };
            samples.push(sample);
        }
        write_float_wav(&path, sample_rate, 1, &samples);

        // Act
        let (measurements, warnings) =
            measure_output(&path, sample_rate, None, None, &sections, None).unwrap();

        // Assert
        assert!((measurements.sample_peak_dbfs.unwrap() - 20.0 * 1.25_f64.log10()).abs() < 0.0001);
        assert_eq!(warnings, ["sample peak exceeds 0 dbfs"]);
        let LoudnessReadout::Measured { measurement } = &measurements.loudness else {
            panic!("loudness must be measured");
        };
        assert!(measurement.integrated_lufs < -5.0 && measurement.integrated_lufs > -30.0);
        assert!(measurement.true_peak_db > 0.0);
        assert!(measurement.loudness_range_lu.is_finite());
        let encoded = serde_json::to_vec(&measurements).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&encoded).unwrap(),
            serde_json::to_value(&measurements).unwrap()
        );

        // Act
        let target = LoudnessMastering {
            integrated_lufs: -14.0,
            true_peak_db: -1.0,
            loudness_range_lu: Some(11.0),
        };
        let report = master(&path, &target, sample_rate, None).unwrap();

        // Assert
        assert!(report.deviation.true_peak_db <= 0.0);
        assert!(report.deviation.integrated_lufs.abs() <= 0.5);
        assert_eq!(report.normalization_type, "limited");
        let (final_measurements, warnings) = measure_output(
            &path,
            sample_rate,
            Some(&report),
            Some(&target),
            &sections,
            None,
        )
        .unwrap();
        assert!(final_measurements.sample_peak_dbfs.unwrap() <= 0.0);
        let LoudnessReadout::Measured { measurement } = &final_measurements.loudness else {
            panic!("final loudness must be measured");
        };
        assert!(
            (measurement.integrated_lufs
                - target.integrated_lufs
                - report.deviation.integrated_lufs)
                .abs()
                < 1.0e-9
        );
        assert!(warnings.is_empty());

        // Arrange
        write_float_wav(&path, sample_rate, 1, &vec![0.0; frames as usize]);

        // Act
        let error =
            measure_output(&path, sample_rate, None, Some(&target), &sections, None).unwrap_err();
        let master_error = master(&path, &target, sample_rate, None).unwrap_err();

        // Assert
        assert!(error.contains("final loudness measurement failed"));
        assert!(master_error.contains("rendered audio is silent"));
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_mastering_preserves_input_and_leaves_no_temporary_files() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-mastering-cancel-{}",
            riffra_core::new_instance_id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("output.wav");
        let samples = vec![0.25_f32; 48_000];
        write_float_wav(&path, 48_000, 1, &samples);
        let bytes = fs::read(&path).unwrap();
        let target = LoudnessMastering {
            integrated_lufs: -14.0,
            true_peak_db: -1.0,
            loudness_range_lu: None,
        };

        // Act
        let error = master(&path, &target, 48_000, Some(&AtomicBool::new(true))).unwrap_err();

        // Assert
        assert!(error.contains("cancelled"));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn measures_score_section_occurrences_without_marker_regression() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-mastering-score-sections-{}",
            riffra_core::new_instance_id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("output.wav");
        let sample_rate = 48_000_u32;
        let timebase = riffra_core::ProjectTimebase::default();
        let marker = [riffra_core::Marker {
            id: "marker".into(),
            name: "Marker".into(),
            tick: 0,
        }];
        let regions = [
            riffra_core::TimelineRegion {
                id: "walk-1".into(),
                name: "walk".into(),
                start_tick: riffra_core::TimelineTick(0),
                end_tick: riffra_core::TimelineTick(3840),
            },
            riffra_core::TimelineRegion {
                id: "walk-2".into(),
                name: "walk".into(),
                start_tick: riffra_core::TimelineTick(3840),
                end_tick: riffra_core::TimelineTick(7680),
            },
            riffra_core::TimelineRegion {
                id: "verse".into(),
                name: "verse".into(),
                start_tick: riffra_core::TimelineTick(7680),
                end_tick: riffra_core::TimelineTick(11520),
            },
        ];
        write_float_wav(&path, sample_rate, 1, &vec![0.25; sample_rate as usize * 6]);
        let sections = SectionPlan::new(&marker, Some(&regions), &timebase, 0, 11520, 6.0).unwrap();

        // Act
        let (measurements, _) =
            measure_output(&path, sample_rate, None, None, &sections, None).unwrap();

        // Assert
        assert_eq!(measurements.sections.len(), 1);
        assert_eq!(
            measurements
                .score_sections
                .iter()
                .map(|section| (section.name.as_str(), section.occurrence, section.complete))
                .collect::<Vec<_>>(),
            [("walk", 1, true), ("walk", 2, true), ("verse", 1, true)]
        );
        assert_eq!(
            measurements
                .score_sections
                .iter()
                .map(|section| (section.start_seconds, section.end_seconds))
                .collect::<Vec<_>>(),
            [(0.0, 2.0), (2.0, 4.0), (4.0, 6.0)]
        );
        assert!(matches!(
            measurements.section_loudness_state,
            riffra_api::output::MeasurementState::Measured
        ));
        assert!(
            measurements
                .score_sections
                .iter()
                .all(|section| section.loudness.is_some())
        );

        // Arrange
        let cropped = SectionPlan::new(&[], Some(&regions), &timebase, 3840, 7680, 2.0).unwrap();

        // Act
        let (cropped_measurements, _) =
            measure_output(&path, sample_rate, None, None, &cropped, None).unwrap();

        // Assert
        assert!(cropped_measurements.sections.is_empty());
        assert_eq!(cropped_measurements.score_sections.len(), 1);
        let section = &cropped_measurements.score_sections[0];
        assert_eq!((section.name.as_str(), section.occurrence), ("walk", 2));
        assert_eq!((section.start_seconds, section.end_seconds), (0.0, 2.0));
        assert!(section.complete);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn measures_relative_segment_levels_and_overlapping_analysis_ranges() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-mastering-ratio-{}",
            riffra_core::new_instance_id()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("output.wav");
        let sample_rate = 48_000_u32;
        let timebase = riffra_core::ProjectTimebase::default();
        let markers = [
            riffra_core::Marker {
                id: "first".into(),
                name: "First".into(),
                tick: 0,
            },
            riffra_core::Marker {
                id: "second".into(),
                name: "Second".into(),
                tick: 3840,
            },
        ];
        let sections = SectionPlan::new(&markers, None, &timebase, 0, 7680, 4.0).unwrap();
        let mut samples = Vec::new();
        for amplitude in [0.25_f32, 0.05_f32] {
            for frame in 0..sample_rate as usize * 2 {
                samples.push(if frame >= sample_rate as usize * 2 - 480 {
                    0.0
                } else {
                    (f64::from(frame as u32) * 440.0 * std::f64::consts::TAU
                        / f64::from(sample_rate))
                    .sin() as f32
                        * amplitude
                });
            }
        }
        write_float_wav(&path, sample_rate, 1, &samples);

        // Act
        let pre = segment_mean_square(&path, sample_rate, 0, 2);
        let pre_ratio = pre / segment_mean_square(&path, sample_rate, 2, 2);

        // Assert
        assert!(
            (pre_ratio - (0.25_f64 / 0.05_f64).powi(2)).abs() < 0.05,
            "pre {pre} ratio {pre_ratio}"
        );

        // Act
        let (measurements, _) =
            measure_output(&path, sample_rate, None, None, &sections, None).unwrap();

        // Assert
        assert_eq!(measurements.sections.len(), 2);
        let ranges = vec![
            riffra_api::params::MeasurementRange {
                name: Some("First".into()),
                start_seconds: 0.0,
                end_seconds: 2.0,
            },
            riffra_api::params::MeasurementRange {
                name: Some("Second".into()),
                start_seconds: 2.0,
                end_seconds: 4.0,
            },
            riffra_api::params::MeasurementRange {
                name: Some("Overlap".into()),
                start_seconds: 1.0,
                end_seconds: 3.0,
            },
        ];

        // Arrange
        let copy = root.join("copy.wav");
        fs::copy(&path, &copy).unwrap();
        let params = riffra_api::params::AnalysisMeasureParams {
            render_id: None,
            paths: Some(vec![
                copy.to_string_lossy().into_owned(),
                path.to_string_lossy().into_owned(),
            ]),
            ranges,
        };
        let sources = crate::analysis::measurement_sources(&root, &params).unwrap();
        let mut progress = Vec::new();

        // Act
        let analyzed =
            crate::analysis::measure_sources(sources, params, &AtomicBool::new(false), |p, _| {
                progress.push(p)
            })
            .unwrap();

        // Assert
        assert_eq!(analyzed.sources.len(), 2);
        assert_eq!(Path::new(&analyzed.sources[0].path), copy);
        assert_eq!(Path::new(&analyzed.sources[1].path), path);
        assert_eq!(progress, [0.0, 0.5, 0.5, 1.0]);
        for source in &analyzed.sources {
            for (actual, expected) in source.sections.iter().zip(&measurements.sections) {
                assert_eq!(
                    serde_json::to_value(&actual.bands).unwrap(),
                    serde_json::to_value(&expected.bands).unwrap()
                );
                assert_eq!(
                    actual.loudness.as_ref().map(|l| l.integrated_lufs),
                    expected.loudness.as_ref().map(|l| l.integrated_lufs)
                );
                assert_eq!(
                    actual
                        .loudness
                        .as_ref()
                        .and_then(|l| l.true_peak.as_ref())
                        .map(|p| (p.db, p.seconds)),
                    expected
                        .loudness
                        .as_ref()
                        .and_then(|l| l.true_peak.as_ref())
                        .map(|p| (p.db, p.seconds))
                );
            }
            assert_eq!(source.sections[2].name.as_deref(), Some("Overlap"));
        }

        assert!(matches!(
            measurements.section_loudness_state,
            riffra_api::output::MeasurementState::Measured
        ));
        let first = measurements.sections[0].loudness.as_ref().unwrap();
        let second = measurements.sections[1].loudness.as_ref().unwrap();
        let expected_difference = 20.0 * (0.25_f64 / 0.05).log10();
        assert!(
            (first.integrated_lufs.unwrap()
                - second.integrated_lufs.unwrap()
                - expected_difference)
                .abs()
                < 0.2
        );
        let peak = first.true_peak.as_ref().unwrap();
        assert!(peak.seconds < 0.1);
        assert!(
            peak.db > second.true_peak.as_ref().unwrap().db + 13.0,
            "first {} second {}",
            peak.db,
            second.true_peak.as_ref().unwrap().db
        );
        assert_eq!(
            peak.position,
            timebase
                .tick_to_musical_position(timebase.seconds_to_ticks(peak.seconds))
                .unwrap()
        );
        fs::remove_dir_all(root).unwrap();
    }
}
