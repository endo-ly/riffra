//! Compact Control responses shared by agent-facing adapters.
//!
//! Mutation results may carry the full canonical session for GUI consumers.
//! Agent adapters replace that heavyweight payload with the mutation receipt
//! while leaving explicit whole-state deliveries untouched. Stem and capture
//! jobs keep their per-section measurements in the Render's `render.json` only.

use riffra_control::{CommandResult, ControlResponse};
use serde_json::{Map, Value, json};

/// Removes heavyweight canonical session data from successful mutation
/// responses while preserving the explicit mutation receipt.
///
/// Results that exist to deliver the canonical state (`session` and
/// `hostBootstrap`) are returned unchanged.
pub fn compact_agent_response(mut response: ControlResponse) -> ControlResponse {
    let Some(mut result) = response.result.take() else {
        return response;
    };
    if result.result_type == "job" {
        omit_section_measurements(&mut result.value);
    }
    if !response.ok
        || matches!(result.result_type.as_str(), "session" | "hostBootstrap")
        || !carries_canonical_session(&result.value)
    {
        response.result = Some(result);
        return response;
    }
    let mut receipt = match result.value {
        Value::Object(mut value) => {
            value.remove("canonical");
            value
        }
        _ => Map::new(),
    };
    let created_entity_ids = receipt
        .remove("createdEntityIds")
        .unwrap_or_else(|| json!({}));
    receipt.insert("createdEntityIds".into(), created_entity_ids);
    receipt.insert(
        "sequence".into(),
        response
            .sequence
            .map_or(Value::Null, |sequence| json!(sequence)),
    );
    response.result = Some(CommandResult {
        result_type: "mutation".into(),
        value: Value::Object(receipt),
    });
    response
}

/// Drops the per-section measurements of each stem or capture, which grow with outputs times
/// sections.
fn omit_section_measurements(job: &mut Value) {
    let outputs = match job.get("kind").and_then(Value::as_str) {
        Some("renderStems") => "/result/stems",
        Some("renderCapture") => "/result/captures",
        _ => return,
    };
    let Some(outputs) = job.pointer_mut(outputs).and_then(Value::as_array_mut) else {
        return;
    };
    for output in outputs {
        if let Some(measurements) = output
            .get_mut("measurements")
            .and_then(Value::as_object_mut)
        {
            measurements.remove("sections");
            measurements.remove("scoreSections");
        }
    }
}

fn carries_canonical_session(value: &Value) -> bool {
    value
        .get("canonical")
        .and_then(|canonical| canonical.get("session"))
        .is_some_and(|session| session.get("arrangement").is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(result_type: &str, value: Value) -> ControlResponse {
        ControlResponse::success(
            "request-1",
            7,
            CommandResult {
                result_type: result_type.into(),
                value,
            },
        )
    }

    #[test]
    fn canonical_state_deliveries_are_not_compacted() {
        // Arrange
        let original = response(
            "hostBootstrap",
            json!({"canonical": {"session": {"arrangement": {"tracks": []}}}}),
        );

        // Act
        let compacted = compact_agent_response(original.clone());

        // Assert
        assert_eq!(compacted, original);
    }

    #[test]
    fn mutation_receipts_drop_the_canonical_session() {
        // Arrange
        let original = response(
            "arrangementMutation",
            json!({
                "canonical": {"session": {"arrangement": {"tracks": [{"id": "track:1"}]}}},
                "createdEntityIds": {"tracks": ["track:1"]},
            }),
        );

        // Act
        let compacted = compact_agent_response(original);

        // Assert
        assert_eq!(compacted.sequence, Some(7));
        let result = compacted.result.unwrap();
        assert_eq!(result.result_type, "mutation");
        assert_eq!(
            result.value,
            json!({"createdEntityIds": {"tracks": ["track:1"]}, "sequence": 7})
        );
    }

    #[test]
    fn multi_output_jobs_keep_whole_file_measurements_only() {
        // Arrange
        let measurements = json!({
            "samplePeakDbfs": -6.0,
            "sections": [{"name": "A"}],
            "scoreSections": [{"name": "verse"}],
        });
        let gain_reductions = json!([{"scoreSections": [{"name": "verse"}]}]);
        let job = |kind: &str, outputs: &str| {
            response(
                "job",
                json!({"kind": kind, "result": {
                    outputs: [{"measurements": measurements}],
                    "gainReductions": gain_reductions,
                }}),
            )
        };

        // Act
        let stems = compact_agent_response(job("renderStems", "stems"));
        let captures = compact_agent_response(job("renderCapture", "captures"));
        let mixdown = compact_agent_response(job("render", "stems"));

        // Assert
        assert_eq!(
            stems.result.unwrap().value["result"]["stems"][0]["measurements"],
            json!({"samplePeakDbfs": -6.0})
        );
        assert_eq!(
            captures.result.unwrap().value["result"],
            json!({
                "captures": [{"measurements": {"samplePeakDbfs": -6.0}}],
                "gainReductions": gain_reductions,
            })
        );
        assert_eq!(mixdown, job("render", "stems"));
    }

    #[test]
    fn unrelated_results_keep_their_payload() {
        // Arrange
        let original = response("tracks", json!({"tracks": [{"id": "track:1"}]}));

        // Act
        let compacted = compact_agent_response(original.clone());

        // Assert
        assert_eq!(compacted, original);
    }
}
