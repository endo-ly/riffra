//! Summaries of the gain reduction time series written beside capture WAVs.

use super::sections::SectionPlan;
use riffra_api::output::{GainReductionSection, GainReductionSummary};
use riffra_core::DeviceId;
use riffra_engine::execution::GainReductionTrace;
use std::{fs, path::Path};

const TRACE_SCHEMA_VERSION: u32 = 1;
/// Mean reduction from which a hop counts as active.
const ACTIVE_THRESHOLD_DB: f64 = -0.5;

/// Reads the trace of one effect and requires it to cover the captured WAVs exactly.
///
/// # Errors
/// Returns an error when the file is unreadable or does not describe this effect and range.
pub(super) fn read_trace(
    path: &Path,
    device_id: &DeviceId,
    sample_rate: u32,
    frames: u64,
) -> Result<GainReductionTrace, String> {
    let bytes = fs::read(path)
        .map_err(|error| format!("gain reduction of '{device_id}' could not be read: {error}"))?;
    let trace: GainReductionTrace = serde_json::from_slice(&bytes)
        .map_err(|error| format!("gain reduction of '{device_id}' is invalid: {error}"))?;
    let mismatch = |detail: String| format!("gain reduction of '{device_id}' {detail}");
    if trace.schema_version != TRACE_SCHEMA_VERSION {
        return Err(mismatch(format!(
            "has unsupported schema version {}",
            trace.schema_version
        )));
    }
    if trace.device_id != *device_id {
        return Err(mismatch(format!("belongs to '{}'", trace.device_id)));
    }
    if trace.sample_rate != sample_rate || trace.frames != frames {
        return Err(mismatch(
            "does not share the capture sample rate and frame count".into(),
        ));
    }
    if trace.hop_frames == 0 {
        return Err(mismatch("has empty hops".into()));
    }
    let hops = frames.div_ceil(u64::from(trace.hop_frames));
    if [&trace.peak_db, &trace.average_db]
        .iter()
        .any(|values| values.len() as u64 != hops)
    {
        return Err(mismatch(format!("does not hold {hops} hops")));
    }
    Ok(trace)
}

/// Summarizes the whole trace.
///
/// # Errors
/// Returns an error when the trace holds no hop.
pub(super) fn summarize(trace: &GainReductionTrace) -> Result<GainReductionSummary, String> {
    summarize_range(trace, 0.0, f64::INFINITY)
        .ok_or_else(|| format!("gain reduction of '{}' is empty", trace.device_id))
}

/// Summarizes each Score section occurrence that contains the start of at least one hop.
pub(super) fn summarize_sections(
    trace: &GainReductionTrace,
    plan: &SectionPlan<'_>,
) -> Vec<GainReductionSection> {
    plan.score_sections
        .iter()
        .filter_map(|section| {
            Some(GainReductionSection {
                name: section.name.clone(),
                occurrence: section.occurrence,
                complete: section.complete,
                summary: summarize_range(trace, section.start_seconds, section.end_seconds)?,
            })
        })
        .collect()
}

/// Weighs every hop that starts inside the half-open range by the frames it covers.
fn summarize_range(
    trace: &GainReductionTrace,
    start_seconds: f64,
    end_seconds: f64,
) -> Option<GainReductionSummary> {
    let hop_frames = u64::from(trace.hop_frames);
    let mut peak_db = 0.0_f64;
    let mut weighted_db = 0.0;
    let mut active_frames = 0;
    let mut total_frames = 0;
    let starts = (0..trace.frames).step_by(trace.hop_frames as usize);
    for ((start, peak), average) in starts.zip(&trace.peak_db).zip(&trace.average_db) {
        let seconds = start as f64 / f64::from(trace.sample_rate);
        if seconds < start_seconds || seconds >= end_seconds {
            continue;
        }
        let frames = hop_frames.min(trace.frames - start);
        peak_db = peak_db.min(*peak);
        weighted_db += average * frames as f64;
        if *average <= ACTIVE_THRESHOLD_DB {
            active_frames += frames;
        }
        total_frames += frames;
    }
    (total_frames > 0).then_some(GainReductionSummary {
        peak_db,
        average_db: weighted_db / total_frames as f64,
        active_ratio: active_frames as f64 / total_frames as f64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_core::{ProjectTimebase, TimelineRegion, TimelineTick};

    /// Ten frames per second; the last of three four-frame hops covers two frames.
    fn trace() -> serde_json::Value {
        serde_json::json!({
            "schemaVersion": 1,
            "deviceId": "device:comp",
            "sampleRate": 10,
            "frames": 10,
            "hopFrames": 4,
            "peakDb": [-1.0, -6.0, -3.0],
            "averageDb": [-0.4, -2.0, -0.5],
        })
    }

    fn region(name: &str, start: u64, end: u64) -> TimelineRegion {
        TimelineRegion {
            id: format!("{name}:{start}"),
            name: name.into(),
            start_tick: TimelineTick(start),
            end_tick: TimelineTick(end),
        }
    }

    #[test]
    fn summaries_weigh_hops_by_length_and_assign_them_by_their_start() {
        // Arrange: 1920 ticks last one second, so the second hop starts inside `verse`.
        let trace: GainReductionTrace = serde_json::from_value(trace()).unwrap();
        let timebase = ProjectTimebase::default();
        let regions = [region("verse", 0, 960), region("chorus", 960, 3840)];
        let plan = SectionPlan::new(&[], Some(&regions), &timebase, 0, 1920, 1.0).unwrap();

        // Act
        let whole = summarize(&trace).unwrap();
        let sections = summarize_sections(&trace, &plan);

        // Assert
        assert_eq!(whole.peak_db, -6.0);
        assert!((whole.average_db - (-0.4 * 4.0 - 2.0 * 4.0 - 0.5 * 2.0) / 10.0).abs() < 1e-12);
        assert!((whole.active_ratio - 0.6).abs() < 1e-12);
        assert_eq!(
            sections
                .iter()
                .map(|section| (
                    section.name.as_str(),
                    section.occurrence,
                    section.complete,
                    section.summary.peak_db,
                    section.summary.active_ratio,
                ))
                .collect::<Vec<_>>(),
            [
                ("verse", 1, true, -6.0, 0.5),
                ("chorus", 1, false, -3.0, 1.0)
            ]
        );
    }

    #[test]
    fn traces_that_do_not_match_the_capture_are_rejected() {
        // Arrange
        let path = std::env::temp_dir().join(format!(
            "riffra-gain-reduction-{}.json",
            riffra_core::new_instance_id()
        ));
        let device_id: DeviceId = "device:comp".try_into().unwrap();
        let read = |field: &str, value: serde_json::Value| {
            let mut trace = trace();
            trace[field] = value;
            fs::write(&path, trace.to_string()).unwrap();
            read_trace(&path, &device_id, 10, 10)
        };

        // Act
        let valid = read("schemaVersion", 1.into());
        let invalid = [
            ("schemaVersion", 2.into()),
            ("deviceId", "device:other".into()),
            ("sampleRate", 20.into()),
            ("frames", 9.into()),
            ("hopFrames", 0.into()),
            ("hopFrames", 5.into()),
            ("averageDb", serde_json::json!([0.0, 0.0])),
        ]
        .map(|(field, value)| (field, read(field, value)));
        fs::remove_file(&path).unwrap();

        // Assert
        assert!(valid.is_ok());
        for (field, result) in invalid {
            assert!(result.is_err(), "{field}");
        }
    }
}
