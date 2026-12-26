//! Measurements of a completed Render WAV, compared with the Project's loudness target.

use super::sections::SectionPlan;
use riffra_api::output::{
    AudioMeasurements, LoudnessReadout, MasteringDeviation, MasteringReport, RangeLoudness,
    SectionLoudness, SectionPeak,
};
use riffra_core::LoudnessMastering;
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

/// Measurements of one completed WAV and the warnings they raise.
pub(super) struct MeasuredOutput {
    pub(super) measurements: AudioMeasurements,
    /// Absent without a target, or when the loudness could not be measured.
    pub(super) mastering: Option<Box<MasteringReport>>,
    pub(super) warnings: Vec<String>,
}

/// Measures multiple completed WAV files in parallel while preserving input order.
pub(super) fn measure_outputs_parallel(
    inputs: &[&Path],
    sample_rate: u32,
    section_plan: &SectionPlan<'_>,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<MeasuredOutput>, (usize, String)> {
    if inputs.is_empty() {
        return Ok(Vec::new());
    }
    if inputs.len() == 1 {
        let measured = measure_output(inputs[0], sample_rate, None, section_plan, cancelled)
            .map_err(|error| (0, error))?;
        return Ok(vec![measured]);
    }
    let worker_count = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(inputs.len());
    let next = AtomicUsize::new(0);
    let aborted = AtomicBool::new(false);
    let results: Vec<Mutex<Option<Result<MeasuredOutput, String>>>> =
        (0..inputs.len()).map(|_| Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| {
                loop {
                    if aborted.load(Ordering::Acquire)
                        || cancelled.is_some_and(|flag| flag.load(Ordering::Acquire))
                    {
                        return;
                    }
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= inputs.len() {
                        return;
                    }
                    let outcome =
                        measure_output(inputs[index], sample_rate, None, section_plan, cancelled);
                    if outcome.is_err() {
                        aborted.store(true, Ordering::Release);
                    }
                    *results[index]
                        .lock()
                        .expect("measurement slot lock poisoned") = Some(outcome);
                }
            });
        }
    });
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        return Err((0, "render was cancelled".into()));
    }
    let mut measured = Vec::with_capacity(inputs.len());
    let mut first_error = None;
    for (index, slot) in results.into_iter().enumerate() {
        match slot.into_inner().expect("measurement slot lock poisoned") {
            Some(Ok(output)) => measured.push(output),
            Some(Err(error)) if first_error.is_none() => first_error = Some((index, error)),
            Some(Err(_)) | None => {}
        }
    }
    if let Some(error) = first_error {
        return Err(error);
    }
    if measured.len() != inputs.len() {
        return Err((measured.len(), "audio measurement did not complete".into()));
    }
    Ok(measured)
}

pub(super) fn measure_output(
    input: &Path,
    sample_rate: u32,
    target: Option<&LoudnessMastering>,
    section_plan: &SectionPlan<'_>,
    cancelled: Option<&AtomicBool>,
) -> Result<MeasuredOutput, String> {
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
    let mut measured = measured_sections.into_iter();
    let mut sections = section_plan.ranges.clone();
    for section in &mut sections {
        let Some(measured) = measured.next() else {
            break;
        };
        section.bands = measured.bands;
        section.loudness = measured
            .loudness
            .map(|loudness| section_loudness(loudness, section_plan))
            .transpose()?;
    }
    let mut score_sections = section_plan.score_sections.clone();
    for section in &mut score_sections {
        let Some(measured) = measured.next() else {
            break;
        };
        section.bands = measured.bands;
        section.loudness = measured
            .loudness
            .map(|loudness| section_loudness(loudness, section_plan))
            .transpose()?;
    }
    let mut warnings = Vec::new();
    if sample_peak_dbfs.is_some_and(|peak| peak > 0.0) {
        warnings.push("sample peak exceeds 0 dbfs".into());
    }
    let mastering = match (target, &loudness) {
        (Some(target), LoudnessReadout::Measured { measurement }) => {
            let deviation = MasteringDeviation {
                integrated_lufs: measurement.integrated_lufs - target.integrated_lufs,
                true_peak_db: measurement.true_peak_db - target.true_peak_db,
                loudness_range_lu: target
                    .loudness_range_lu
                    .map(|target| measurement.loudness_range_lu - target),
            };
            if deviation.true_peak_db > 0.0 {
                warnings.push("true peak exceeds the configured ceiling".into());
            }
            if deviation.integrated_lufs.abs() > 0.5 {
                warnings.push(
                    "integrated loudness differs from the target by more than 0.5 lufs".into(),
                );
            }
            if deviation.loudness_range_lu.is_some_and(|range| range > 0.5) {
                warnings.push("loudness range exceeds the target by more than 0.5 lu".into());
            }
            Some(Box::new(MasteringReport {
                target: target.clone(),
                deviation,
            }))
        }
        (Some(_), LoudnessReadout::Unavailable { reason }) => {
            warnings.push(format!("loudness target could not be checked: {reason}"));
            None
        }
        (None, LoudnessReadout::Measured { .. } | LoudnessReadout::Unavailable { .. }) => None,
    };
    Ok(MeasuredOutput {
        measurements: AudioMeasurements {
            sample_peak_dbfs,
            section_loudness_state,
            loudness,
            sections,
            score_sections,
        },
        mastering,
        warnings,
    })
}

/// Places the measured peak of a range at its musical position in the Project.
fn section_loudness(
    loudness: RangeLoudness,
    section_plan: &SectionPlan<'_>,
) -> Result<SectionLoudness, String> {
    let timebase = section_plan.timebase;
    let origin = timebase.ticks_to_seconds(section_plan.start_tick);
    let true_peak = loudness
        .true_peak
        .map(|peak| {
            timebase
                .tick_to_musical_position(timebase.seconds_to_ticks(origin + peak.seconds))
                .map(|position| SectionPeak {
                    db: peak.db,
                    seconds: peak.seconds,
                    position,
                })
                .map_err(|error| error.to_string())
        })
        .transpose()?;
    Ok(SectionLoudness {
        integrated_lufs: loudness.integrated_lufs,
        true_peak,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::measurement::write_float_wav;
    use std::fs;

    #[test]
    fn compares_a_completed_wav_with_the_target_without_changing_it() {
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
        let MeasuredOutput {
            measurements,
            mastering,
            warnings,
        } = measure_output(&path, sample_rate, None, &sections, None).unwrap();

        // Assert
        assert!((measurements.sample_peak_dbfs.unwrap() - 20.0 * 1.25_f64.log10()).abs() < 0.0001);
        assert!(mastering.is_none());
        assert_eq!(warnings, ["sample peak exceeds 0 dbfs"]);
        let LoudnessReadout::Measured { measurement } = &measurements.loudness else {
            panic!("loudness must be measured");
        };
        assert!(measurement.integrated_lufs < -5.0 && measurement.integrated_lufs > -30.0);
        assert!(measurement.true_peak_db > 0.0);
        assert!(measurement.loudness_range_lu.is_finite());

        // Arrange
        let target = LoudnessMastering {
            integrated_lufs: -14.0,
            true_peak_db: -1.0,
            loudness_range_lu: Some(11.0),
        };
        let bytes = fs::read(&path).unwrap();

        // Act
        let MeasuredOutput {
            mastering,
            warnings,
            ..
        } = measure_output(&path, sample_rate, Some(&target), &sections, None).unwrap();

        // Assert
        let deviation = mastering.unwrap().deviation;
        assert_eq!(
            deviation.integrated_lufs,
            measurement.integrated_lufs - target.integrated_lufs
        );
        assert_eq!(
            deviation.true_peak_db,
            measurement.true_peak_db - target.true_peak_db
        );
        assert_eq!(
            deviation.loudness_range_lu,
            Some(measurement.loudness_range_lu - 11.0)
        );
        assert_eq!(
            warnings,
            [
                "sample peak exceeds 0 dbfs",
                "true peak exceeds the configured ceiling",
                "integrated loudness differs from the target by more than 0.5 lufs",
            ]
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);

        // Arrange
        write_float_wav(&path, sample_rate, 1, &vec![0.0; frames as usize]);

        // Act
        let MeasuredOutput {
            mastering,
            warnings,
            ..
        } = measure_output(&path, sample_rate, Some(&target), &sections, None).unwrap();

        // Assert
        assert!(mastering.is_none());
        assert_eq!(
            warnings,
            [
                "loudness target could not be checked: loudness measurement is missing finite integrated_lufs"
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn measures_score_section_occurrences_without_marker_regression() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-output-score-sections-{}",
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
        let measurements = measure_output(&path, sample_rate, None, &sections, None)
            .unwrap()
            .measurements;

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
        let cropped_measurements = measure_output(&path, sample_rate, None, &cropped, None)
            .unwrap()
            .measurements;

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
            "riffra-output-ratio-{}",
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
        let measurements = measure_output(&path, sample_rate, None, &sections, None)
            .unwrap()
            .measurements;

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

    #[test]
    fn parallel_measurement_preserves_order_and_reports_exact_failure_or_cancellation() {
        // Arrange
        let root = std::env::temp_dir().join(format!(
            "riffra-parallel-measure-{}",
            riffra_core::new_instance_id()
        ));
        fs::create_dir(&root).unwrap();
        let sample_rate = 48_000_u32;
        let timebase = riffra_core::ProjectTimebase::default();
        let sections = SectionPlan::new(&[], None, &timebase, 0, 1920, 1.0).unwrap();
        let amplitudes = [0.1_f32, 0.25, 0.5];
        let paths = amplitudes
            .iter()
            .enumerate()
            .map(|(index, &amplitude)| {
                let path = root.join(format!("stem-{index}.wav"));
                let samples = (0..sample_rate)
                    .flat_map(|frame| {
                        let sample = (f64::from(frame) * 440.0 * std::f64::consts::TAU
                            / f64::from(sample_rate))
                        .sin() as f32
                            * amplitude;
                        [sample, sample]
                    })
                    .collect::<Vec<_>>();
                write_float_wav(&path, sample_rate, 2, &samples);
                path
            })
            .collect::<Vec<_>>();
        let refs = paths
            .iter()
            .map(std::path::PathBuf::as_path)
            .collect::<Vec<_>>();

        // Act
        let measured = measure_outputs_parallel(&refs, sample_rate, &sections, None).unwrap();

        // Assert: outputs keep the caller's order.
        assert_eq!(measured.len(), amplitudes.len());
        for (output, &amplitude) in measured.iter().zip(&amplitudes) {
            let expected = 20.0 * f64::from(amplitude).log10();
            assert!((output.measurements.sample_peak_dbfs.unwrap() - expected).abs() < 0.01);
        }

        // Act: a missing file in the middle reports its exact index rather than a skipped slot.
        let missing = root.join("missing.wav");
        let with_failure = [refs[0], missing.as_path(), refs[2]];
        let (failed_index, _) =
            measure_outputs_parallel(&with_failure, sample_rate, &sections, None)
                .err()
                .expect("missing file must fail");
        assert_eq!(failed_index, 1);

        // Act: cancellation stops before measuring.
        let cancelled = AtomicBool::new(true);
        let (_, cancel_message) =
            measure_outputs_parallel(&refs, sample_rate, &sections, Some(&cancelled))
                .err()
                .expect("cancelled measurement must fail");
        assert_eq!(cancel_message, "render was cancelled");

        fs::remove_dir_all(root).unwrap();
    }
}
