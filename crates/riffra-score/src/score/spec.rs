use riffra_api::output::{ScoreSpec, ScoreSpecTopicSummary};
use riffra_api::params::ScoreSpecTopic;
use riffra_core::{
    InternalEffectCatalog, InternalEffectSpec, InternalParamValue, InternalParameterSpec,
    ParameterUnit,
};

const SCORE_YAML_DOC: &str = include_str!("../../../../docs/score-yaml.md");

struct TopicMeta {
    topic: ScoreSpecTopic,
    slug: &'static str,
    heading: &'static str,
    summary: &'static str,
}

const TOPICS: &[TopicMeta] = &[
    TopicMeta {
        topic: ScoreSpecTopic::Structure,
        slug: "structure",
        heading: "## 1. 全体構造と基本設定",
        summary: "目的と原則、meta（tuning・master・fade_out_seconds含む）、form、組込みスケール",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Pitch,
        slug: "pitch",
        heading: "## 2. 音高とスケール",
        summary: "度数記法、オクターブ記号、relative_to、register、cトークン、tonic上書き",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Pattern,
        slug: "pattern",
        heading: "## 3. 時間とパターン",
        summary: "共通時間軸、パターン文法（:長さ・連符・|・||）、フレーズ（単音・重音）・ドラム・ペダル、奏法記号とvelocity合成、スウィング、timing_offset_steps",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Chords,
        slug: "chords",
        heading: "## 4. コード進行",
        summary: "コード記法、修飾子、chords bars（均等分割・明示長・食い<・|表明）",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Materials,
        slug: "materials",
        heading: "## 5. フレーズと継承",
        summary: "phrases（from/replace/use/pickup_steps）、sections.fromのparts/drumsマージ、drums.overrides",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Sections,
        slug: "sections",
        heading: "## 6. セクション構成・時間変更・端数小節",
        summary: "parts、pedal、drums、audio_clips、time_changes、last_bar_quarters、拍子単位",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Instruments,
        slug: "instruments",
        heading: "## 7. 楽器・音源・キット",
        summary: "instruments（内蔵・VST3 source・kit・audio・effects）、kits",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Events,
        slug: "events",
        heading: "## 8. 演奏イベントと奏法制御",
        summary: "events[]全種別（hit/phrase/sustain/pitch_bend/mod_wheel/aftertouch/automation統一）、内蔵音源vsVST3制御境界、source.articulations・cc",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Mix,
        slug: "mix",
        heading: "## 9. ミックスとオートメーション",
        summary: "mix.tracks・buses・sidechain・master・automation・ducking",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Diagnostics,
        slug: "diagnostics",
        heading: "## 10. 解析・診断・フィールド契約",
        summary: "YAML構文制約、識別子ルール、診断、未実装拡張、全フィールド契約一覧表",
    },
];

const EFFECTS_TITLE: &str = "内蔵エフェクトのパラメーター";

const OVERVIEW_TEMPLATE: &str = r#"# Riffra Score YAML 概要

最小の Score YAML 雛形:

```yaml
meta: { title: Example, bpm: 120, meter: 4/4 }
form:
  - { section: verse, bars: 2, tonic: C, scale: ionian }
sections:
  verse:
    velocity: 100
    chords: ["1:maj7 4:maj7", "5:7 1:maj7"]
    parts:
      lead:
        instrument: lead
        phrase: ["(3 5 7)^!@96 . 1' . 3 . 2 . 1 . . . . . . . || 2' - . . 5 - . . 7 - . . 1' - - -"]
      keys:
        instrument: piano
        pedal: ["p--- ---- p--- ----", "p--- ---- ---- ----"]
        phrase: ["(1 3 5):4 (4 6 1'):4 (3 5 7):8 | (5 7 2'):8~ (4 6 1'):8"]
    drums:
      kick: "X... .... | X... ...."
      hat: "xoxx xoxx | xoxx xoxX"
instruments:
  lead: { preset: LEAD/001-analog-saw-lead }
  piano: { source: { vst3: { plugin: Example Piano } } }
  kick: { preset: DRUM/001-hard-punch-kick, trigger_note_midi: 36 }
  hat: { preset: DRUM/002-closed-hat, trigger_note_midi: 42 }
```

詳細仕様は `topic` を指定して取得してください（`structure`, `pitch`, `pattern`, `chords`, `materials`, `sections`, `instruments`, `events`, `mix`, `diagnostics`, `effects`）。
"#;

pub fn get(topic: Option<ScoreSpecTopic>) -> ScoreSpec {
    let effects = InternalEffectCatalog::specs();
    let available_topics = TOPICS
        .iter()
        .map(|meta| ScoreSpecTopicSummary {
            topic: meta.slug.to_owned(),
            title: meta.heading.trim_start_matches("## ").to_owned(),
            summary: meta.summary.to_owned(),
        })
        .chain([ScoreSpecTopicSummary {
            topic: "effects".to_owned(),
            title: EFFECTS_TITLE.to_owned(),
            summary: effects
                .iter()
                .map(effect_name)
                .collect::<Vec<_>>()
                .join("、"),
        }])
        .collect();

    let (topic_name, content) = match topic.unwrap_or(ScoreSpecTopic::Overview) {
        ScoreSpecTopic::Overview => ("overview".to_owned(), OVERVIEW_TEMPLATE.to_owned()),
        ScoreSpecTopic::Effects => ("effects".to_owned(), effects_reference(effects)),
        selected => {
            let index = TOPICS
                .iter()
                .position(|meta| meta.topic == selected)
                .expect("all chapter topics are in TOPICS");
            let meta = &TOPICS[index];
            let next_heading = TOPICS.get(index + 1).map(|next| next.heading);
            let section = slice_chapter(meta.heading, next_heading);
            (meta.slug.to_owned(), section.to_owned())
        }
    };

    ScoreSpec {
        topic: topic_name,
        available_topics,
        content,
    }
}

fn effect_name(spec: &InternalEffectSpec) -> String {
    let kind = spec.effect_type.kind_name();
    match spec.effect_type.mode_name() {
        Some(mode) => format!("{kind}/{mode}"),
        None => kind.to_owned(),
    }
}

/// Lists the parameters of every native effect as the catalog defines them.
fn effects_reference(effects: &[InternalEffectSpec]) -> String {
    let mut content = format!(
        "## {EFFECTS_TITLE}\n\n見出しは `type` または `type/mode`。\
         各行は `params` の ID、値域と単位、既定値。\n"
    );
    for spec in effects {
        content.push_str(&format!("\n### {}\n\n", effect_name(spec)));
        for parameter in &spec.parameters {
            let range = value_range(parameter);
            let default = match &parameter.default {
                InternalParamValue::Number(value) => value.to_string(),
                InternalParamValue::Bool(value) => value.to_string(),
                InternalParamValue::Choice(label) => label.clone(),
            };
            content.push_str(&format!("- `{}`: {range}（{default}）\n", parameter.id));
        }
    }
    content
}

fn value_range(parameter: &InternalParameterSpec) -> String {
    let unit = match parameter.unit {
        ParameterUnit::Bool => return "true | false".to_owned(),
        ParameterUnit::Discrete => return parameter.choices.join(" | "),
        ParameterUnit::Hz => "Hz",
        ParameterUnit::Db => "dB",
        ParameterUnit::Ms => "ms",
        ParameterUnit::Percent => "%",
        ParameterUnit::Ratio => "比率",
        ParameterUnit::Q => "Q",
        ParameterUnit::Degrees => "度",
        ParameterUnit::Bits => "bit",
    };
    format!("{}..{} {unit}", parameter.minimum, parameter.maximum)
}

fn slice_chapter<'a>(heading: &str, next_heading: Option<&str>) -> &'a str {
    let start = SCORE_YAML_DOC
        .find(heading)
        .expect("score-yaml.md must contain chapter heading");
    let rest = &SCORE_YAML_DOC[start..];
    match next_heading {
        Some(next) => {
            let needle = format!("\n{next}");
            let end = rest
                .find(&needle)
                .expect("score-yaml.md must contain next chapter heading");
            rest[..end].trim_end()
        }
        None => rest.trim_end(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_example_is_a_compilable_score() {
        let yaml = OVERVIEW_TEMPLATE
            .split("```yaml\n")
            .nth(1)
            .expect("overview contains a yaml example")
            .split("```")
            .next()
            .expect("yaml example is closed");
        crate::score::compile(yaml).expect("overview example compiles");
    }

    #[test]
    fn every_topic_slices_its_chapter_cleanly() {
        for meta in TOPICS {
            let spec = get(Some(meta.topic));
            assert_eq!(spec.topic, meta.slug);
            assert!(
                spec.content.starts_with(meta.heading),
                "topic {} did not start with {}",
                meta.slug,
                meta.heading
            );
            assert!(!spec.content.is_empty());
        }
    }
}
