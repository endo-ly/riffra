//! Renders a Score document as YAML.
//!
//! The document is a `serde_json::Value` built by the caller. Rendering is
//! deterministic: the same value always produces the same text. Maps and
//! sequences that contain only scalars and fit on one line are written in flow
//! form; everything else is written as blocks. Drum patterns that sound together
//! are aligned one instrument per line, and an automation target keeps to one
//! line unless a curve is a list.

use serde_json::{Map, Value};

/// Longest flow-form collection, including its brackets.
const INLINE_LIMIT: usize = 96;

/// Renders one Score document as YAML text.
pub fn yaml(document: &Value) -> String {
    let Value::Object(fields) = document else {
        return format!("{}\n", scalar(document));
    };
    let mut output = String::new();
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("drums", Value::Object(definitions)) if !definitions.is_empty() => {
                open(key, 0, &mut output);
                for (name, definition) in definitions {
                    drums(name, definition, &mut output);
                }
            }
            ("mix", Value::Object(mix)) if mix.contains_key("automation") => {
                open(key, 0, &mut output);
                for (key, value) in mix {
                    if key == "automation" {
                        automation(value, &mut output);
                    } else {
                        entry(key, value, 2, &mut output);
                    }
                }
            }
            _ => entry(key, value, 0, &mut output),
        }
    }
    output
}

/// Writes one drum definition with every instrument on its own line.
fn drums(name: &str, definition: &Value, output: &mut String) {
    let Some(fields) = definition.as_object().filter(|fields| !fields.is_empty()) else {
        return entry(name, definition, 2, output);
    };
    open(name, 2, output);
    if !fields.contains_key("items") {
        return patterns(fields, 4, output);
    }
    for (key, value) in fields {
        match value {
            Value::Array(items) if key == "items" && !items.is_empty() => {
                open(key, 4, output);
                for item in items {
                    match item {
                        Value::Object(fields) if !fields.is_empty() => {
                            let mut nested = String::new();
                            patterns(fields, 8, &mut nested);
                            output.push_str("      - ");
                            output.push_str(&nested[8..]);
                        }
                        _ => seq_block(std::slice::from_ref(item), 6, output),
                    }
                }
            }
            _ => entry(key, value, 4, output),
        }
    }
}

/// Writes one field per line with the pattern strings starting at one column.
fn patterns(fields: &Map<String, Value>, indent: usize, output: &mut String) {
    let width = fields
        .iter()
        .filter(|(_, value)| value.is_string())
        .map(|(key, _)| key_text(key).len())
        .max()
        .unwrap_or(0);
    for (key, value) in fields {
        if value.is_string() {
            let key = key_text(key);
            push_indent(indent, output);
            output.push_str(&key);
            output.push(':');
            push_indent(width - key.len() + 1, output);
            output.push_str(&scalar(value));
            output.push('\n');
        } else {
            entry(key, value, indent, output);
        }
    }
}

/// Writes the groups of `mix.automation`, whose targets lie one level below the
/// master and two levels below the others.
fn automation(value: &Value, output: &mut String) {
    let Some(groups) = value.as_object().filter(|groups| !groups.is_empty()) else {
        return entry("automation", value, 2, output);
    };
    open("automation", 2, output);
    for (group, targets) in groups {
        curves(
            group,
            targets,
            if group == "master" { 1 } else { 2 },
            4,
            output,
        );
    }
}

/// Writes the targets `depth` levels below `key`, one per line, or one section
/// per line when a curve is a list.
fn curves(key: &str, value: &Value, depth: usize, indent: usize, output: &mut String) {
    match value {
        Value::Object(fields) if depth > 0 && !fields.is_empty() => {
            open(key, indent, output);
            for (key, value) in fields {
                curves(key, value, depth - 1, indent + 2, output);
            }
        }
        Value::Object(sections) if !sections.values().any(Value::is_array) => {
            push_indent(indent, output);
            output.push_str(&key_text(key));
            output.push_str(": ");
            output.push_str(&scalar(value));
            output.push('\n');
        }
        Value::Object(sections) => {
            open(key, indent, output);
            map_block(sections, indent + 2, output);
        }
        _ => entry(key, value, indent, output),
    }
}

fn open(key: &str, indent: usize, output: &mut String) {
    push_indent(indent, output);
    output.push_str(&key_text(key));
    output.push_str(":\n");
}

fn map_block(fields: &Map<String, Value>, indent: usize, output: &mut String) {
    for (key, value) in fields {
        entry(key, value, indent, output);
    }
}

fn entry(key: &str, value: &Value, indent: usize, output: &mut String) {
    push_indent(indent, output);
    output.push_str(&key_text(key));
    if let Some(text) = inline(value) {
        output.push_str(": ");
        output.push_str(&text);
        output.push('\n');
        return;
    }
    match value {
        Value::Object(fields) if fields.is_empty() => {
            output.push_str(": {}\n");
        }
        Value::Array(items) if items.is_empty() => {
            output.push_str(": []\n");
        }
        Value::Object(fields) => {
            output.push_str(":\n");
            map_block(fields, indent + 2, output);
        }
        Value::Array(items) => {
            output.push_str(":\n");
            seq_block(items, indent + 2, output);
        }
        _ => {
            output.push_str(": ");
            output.push_str(&scalar(value));
            output.push('\n');
        }
    }
}

fn seq_block(items: &[Value], indent: usize, output: &mut String) {
    for item in items {
        push_indent(indent, output);
        if let Some(text) = inline(item) {
            output.push_str("- ");
            output.push_str(&text);
            output.push('\n');
            continue;
        }
        match item {
            Value::Object(fields) if fields.is_empty() => output.push_str("- {}\n"),
            Value::Array(items) if items.is_empty() => output.push_str("- []\n"),
            Value::Object(fields) => {
                let mut nested = String::new();
                map_block(fields, indent + 2, &mut nested);
                output.push_str("- ");
                output.push_str(&nested[indent + 2..]);
            }
            Value::Array(items) => {
                output.push_str("-\n");
                seq_block(items, indent + 2, output);
            }
            _ => {
                output.push_str("- ");
                output.push_str(&scalar(item));
                output.push('\n');
            }
        }
    }
}

fn push_indent(indent: usize, output: &mut String) {
    output.extend(std::iter::repeat_n(' ', indent));
}

/// Renders a value in flow form when its whole subtree fits on one line.
fn inline(value: &Value) -> Option<String> {
    let text = inline_text(value)?;
    (text.len() <= INLINE_LIMIT).then_some(text)
}

fn inline_text(value: &Value) -> Option<String> {
    match value {
        Value::Array(items) => {
            let mut text = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    text.push_str(", ");
                }
                text.push_str(&inline_text(item)?);
            }
            text.push(']');
            Some(text)
        }
        Value::Object(fields) => {
            let mut text = String::from("{");
            for (index, (key, value)) in fields.iter().enumerate() {
                if index > 0 {
                    text.push_str(", ");
                }
                text.push_str(&key_text(key));
                text.push_str(": ");
                text.push_str(&inline_text(value)?);
            }
            text.push('}');
            Some(text)
        }
        other => Some(scalar(other)),
    }
}

/// Returns the text of a mapping key, which may join IDs with punctuation that
/// only has a meaning at the edge of a plain scalar.
fn key_text(key: &str) -> String {
    let inner = |character| matches!(character, '.' | '#' | ':' | '-');
    let joined = !key.starts_with(inner)
        && !key.ends_with(inner)
        && plain(&key.replace(inner, "_")).is_some()
        && key.parse::<f64>().is_err();
    if joined { key.to_owned() } else { quoted(key) }
}

fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => plain(value).map_or_else(|| quoted(value), str::to_owned),
        Value::Array(_) | Value::Object(_) => inline_text(value).unwrap_or_else(|| "{}".into()),
    }
}

fn quoted(value: &str) -> String {
    serde_json::to_string(value).expect("strings serialize")
}

/// Returns the text of a plain scalar when the parser reads it back verbatim.
fn plain(value: &str) -> Option<&str> {
    if value.is_empty()
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '/'))
        || matches!(value, "true" | "false" | "null")
        || value.parse::<f64>().is_ok()
    {
        return None;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::Source;
    use serde_json::json;

    fn reparse(text: &str) -> Value {
        crate::score::parse::parse(text, &mut Source::default()).expect("emitted YAML parses")
    }

    #[test]
    fn scalar_only_collections_use_flow_form_and_the_rest_use_blocks() {
        let document = json!({
            "meta": {"title": "Song", "bpm": 120},
            "form": [
                {"section": "intro", "bars": 4, "tonic": "C", "scale": "ionian"},
                {"section": "verse", "bars": 8, "tonic": "A", "scale": "aeolian"}
            ],
            "sections": {
                "intro": {
                    "notes": "A long enough description that the map cannot share a line.",
                    "parts": {"main": {"instrument": "lead", "phrase": "intro_line"}}
                }
            },
            "phrases": {"intro_line": ["1:16 3:16", "5:16 7:16"]}
        });

        let text = yaml(&document);

        assert!(
            text.contains("form:\n  - {section: intro, bars: 4, tonic: C, scale: ionian}\n"),
            "{text}"
        );
        assert!(
            text.contains("    parts: {main: {instrument: lead, phrase: intro_line}}\n"),
            "{text}"
        );
        assert!(
            text.contains("phrases: {intro_line: [\"1:16 3:16\", \"5:16 7:16\"]}\n"),
            "{text}"
        );
        assert!(text.ends_with('\n'));
    }

    #[test]
    fn values_that_read_differently_are_quoted() {
        let document = json!({
            "meta": {"title": "021", "bpm": 120.0},
            "values": [
                "1:4", "#4", "x... X...", "true", "", " score", "a: b",
                "3/4", "verse_2", "b2", "-1/8", "C"
            ]
        });

        let text = yaml(&document);

        assert!(text.contains("title: \"021\""), "{text}");
        assert!(text.contains("bpm: 120.0"), "{text}");
        for quoted in [
            "\"1:4\"",
            "\"#4\"",
            "\"x... X...\"",
            "\"true\"",
            "\"\"",
            "\" score\"",
            "\"a: b\"",
            "\"-1/8\"",
        ] {
            assert!(text.contains(quoted), "{quoted} in {text}");
        }
        for plain in ["3/4", "verse_2", "b2", "C"] {
            assert!(text.contains(plain), "{plain} in {text}");
        }
    }

    #[test]
    fn emitted_documents_read_back_as_the_same_value() {
        let document = json!({
            "meta": {"title": "Round trip", "bpm": 128.5, "meter": "6/8"},
            "form": [
                {"section": "a", "bars": 2, "tonic": "D", "scale": "dorian"},
                {"section": "b", "bars": 1, "tonic": "D"}
            ],
            "sections": {
                "a": {
                    "parts": {"main": {"instrument": "lead", "phrase": "a_line"}},
                    "chords": ["1:m7", "<4:7"],
                    "events": [
                        {"kind": "cc", "instrument": "lead", "at": {"bar": 1, "step": 3}, "number": 11, "value": 96},
                        {"kind": "automation", "instrument": "lead", "at": {"bar": 2, "offset_quarters": "1/8"}, "duration_quarters": "1", "control": "pitch_bend", "from_value": -1.0, "to_value": 1.0}
                    ]
                },
                "b": {"notes": "ほかの調"}
            },
            "phrases": {"a_line": {"items": [".:4 1:12", "3:16"], "pickup_steps": 0}},
            "instruments": {
                "lead": {"source": {"vst3": {"plugin": "Synth", "state": "states/lead.json"}}, "gain_db": -3.5}
            },
            "drums": {
                "beat": {"velocity": 88, "items": [
                    {"kick": "x... ....", "closed_hat": "x.x. x.x.", "times": 2},
                    {"use": "fill", "bars": [1, 2], "kick": null}
                ]},
                "simple": {"kick": "x... ....", "closed_hat": "x.x. x.x."}
            },
            "mix": {
                "tracks": {"lead": {"output": "music", "sends": {"room": -9}}},
                "automation": {
                    "tracks": {"lead": {
                        "eq.Threshold (dB)": {"a": -6},
                        "room.mix": {"a": 0, "a#2": "1=0 ->2.9=12 3=0 ->4.9=12 5=0 ->6.9=12", "b": "1=0 ->2.9=12 3=0 ->4.9=12"},
                        "send:room": {"a": ["1=0 ->2.9=12", "3=0"], "b": -9}
                    }},
                    "master": {"gain": {"a": -1}}
                }
            }
        });

        let text = yaml(&document);

        assert_eq!(reparse(&text), document);
        for lines in [
            r#"
    items:
      - kick:       "x... ...."
        closed_hat: "x.x. x.x."
        times: 2
      - use: fill
        bars: [1, 2]
        kick: null
  simple:
    kick:       "x... ...."
    closed_hat: "x.x. x.x."
"#,
            r#"
  automation:
    tracks:
      lead:
        "eq.Threshold (dB)": {a: -6}
        room.mix: {a: 0, a#2: "1=0 ->2.9=12 3=0 ->4.9=12 5=0 ->6.9=12", b: "1=0 ->2.9=12 3=0 ->4.9=12"}
        send:room:
          a: ["1=0 ->2.9=12", "3=0"]
          b: -9
    master:
      gain: {a: -1}
"#,
        ] {
            assert!(text.contains(lines), "{text}");
        }
        assert_eq!(yaml(&reparse(&text)), text);
    }
}
