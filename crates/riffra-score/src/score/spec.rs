use riffra_api::output::ScoreSpec;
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
        summary: "meta（テンポ・拍子・調律・マスター・フェードアウト）、form、使えるスケール",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Pitch,
        slug: "pitch",
        heading: "## 2. 音高とスケール",
        summary: "度数、変化記号、オクターブ、register、relative_to、tonic の上書き",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Pattern,
        slug: "pattern",
        heading: "## 3. 時間とパターン",
        summary: "パターン文字列の文法（長さ・連符・小節線）、フレーズ、奏法記号と強さ、pedal、音色の動き（automation）、ドラム、スウィング、タイミングのずれ",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Chords,
        slug: "chords",
        heading: "## 4. コード進行",
        summary: "コードの書き方と、chords での小節の割り方・食い",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Materials,
        slug: "materials",
        heading: "## 5. フレーズと継承",
        summary: "フレーズ辞書（phrases）の再利用・差し替え・弱起、セクションの継承（from）、ドラムの再利用と上書き",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Sections,
        slug: "sections",
        heading: "## 6. セクション構成・時間変更・端数小節",
        summary: "parts の全フィールド、drums、audio_clips、time_changes、部分小節、拍子ごとのステップ数",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Instruments,
        slug: "instruments",
        heading: "## 7. 楽器・音源・キット",
        summary: "instruments の定義、VST3 音源、キット、effects の並べ方",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Events,
        slug: "events",
        heading: "## 8. 演奏イベントと奏法制御",
        summary: "events の全種類（単発の音・フレーズ・無音・強弱・ペダル・演奏制御）、音源ごとに使える制御、奏法の切り替え、CC",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Mix,
        slug: "mix",
        heading: "## 9. ミックスとオートメーション",
        summary: "mix（トラック・バス・センド・サイドチェイン・マスター）、曲を通した音量やエフェクトの動き（automation）、ダッキング",
    },
    TopicMeta {
        topic: ScoreSpecTopic::Diagnostics,
        slug: "diagnostics",
        heading: "## 10. 解析・診断・フィールド契約",
        summary: "YAML の制約、エラーと警告、全フィールドの一覧表",
    },
];

const OVERVIEW_TEMPLATE: &str = r#"# Riffra Score YAML 概要

最小の Score YAML 雛形:

```yaml
meta: { title: Example, bpm: 120, meter: 4/4 }
form:
  - { section: verse, bars: 2, tonic: C, scale: ionian }
sections:
  verse:
    velocity: 100
    chords: "1:maj7 4:maj7 || 5:7 1:maj7"
    parts:
      lead:
        instrument: lead
        automation: { mod_wheel: "0:16 | 0->0.6:16" }
        phrase: ["(3 5 7)^!@96 . 1' . 3 . 2 . 1 . . . . . . . || 2' - . . 5 - . . 7 - . . 1' - - -"]
      keys:
        instrument: piano
        pedal: "p--- ---- | p--- ---- || p--- ---- | ---- ----"
        phrase: ["(1 3 5):4 (4 6 1'):4 (3 5 7):8 | (5 7 2'):8~ (4 6 1'):8"]
    drums:
      items:
        - kick: "X... .... | X... .... || X... ..x. | X... ...."
          hat:  "xoxx xoxx | xoxx xoxX"
instruments:
  lead: { preset: LEAD/001-analog-saw-lead }
  piano: { source: { vst3: { plugin: Example Piano } } }
  kick: { preset: DRUM/001-hard-punch-kick, trigger_note_midi: 36 }
  hat: { preset: DRUM/006-808-closed-hat, trigger_note_midi: 42 }
```
"#;

pub fn get(topics: &[ScoreSpecTopic]) -> ScoreSpec {
    if topics.is_empty() {
        return ScoreSpec {
            content: overview(),
        };
    }
    let mut seen = Vec::new();
    let mut chapters = Vec::new();
    for &topic in topics {
        if seen.contains(&topic) {
            continue;
        }
        seen.push(topic);
        chapters.push(match topic {
            ScoreSpecTopic::Overview => overview(),
            ScoreSpecTopic::Effects => effects_reference(InternalEffectCatalog::specs()),
            ScoreSpecTopic::Structure
            | ScoreSpecTopic::Pitch
            | ScoreSpecTopic::Pattern
            | ScoreSpecTopic::Chords
            | ScoreSpecTopic::Materials
            | ScoreSpecTopic::Sections
            | ScoreSpecTopic::Instruments
            | ScoreSpecTopic::Events
            | ScoreSpecTopic::Mix
            | ScoreSpecTopic::Diagnostics => chapter(topic).to_owned(),
        });
    }
    ScoreSpec {
        content: chapters.join("\n\n"),
    }
}

fn overview() -> String {
    let mut content = format!(
        "{OVERVIEW_TEMPLATE}\n## トピック一覧\n\n\
         必要なトピックは 1 度にまとめて指定できる。\n\n"
    );
    for meta in TOPICS {
        content.push_str(&format!("- `{}`: {}\n", meta.slug, meta.summary));
    }
    content.push_str("- `effects`: 内蔵エフェクトの全パラメーターの ID・値域・既定値");
    content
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
    let mut content = String::from(
        "## 内蔵エフェクトのパラメーター\n\n見出しは `type` または `type/mode`。\
         各行は `params` の ID、値域と単位、既定値。\n",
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
    content.trim_end().to_owned()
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

fn chapter(topic: ScoreSpecTopic) -> &'static str {
    let heading = TOPICS
        .iter()
        .find(|meta| meta.topic == topic)
        .expect("every chapter topic is in TOPICS")
        .heading;
    let start = SCORE_YAML_DOC
        .find(&format!("\n{heading}\n"))
        .expect("score-yaml.md contains every topic heading")
        + 1;
    let body = &SCORE_YAML_DOC[start..];
    let end = body.find("\n## ").unwrap_or(body.len());
    body[..end].trim_end()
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
    fn every_chapter_of_the_document_is_a_topic() {
        let headings = SCORE_YAML_DOC
            .lines()
            .filter(|line| line.starts_with("## "))
            .collect::<Vec<_>>();
        let topics = TOPICS.iter().map(|meta| meta.heading).collect::<Vec<_>>();
        assert_eq!(headings, topics);
    }

    #[test]
    fn topics_return_only_their_chapters_in_the_requested_order() {
        let spec = get(&[
            ScoreSpecTopic::Mix,
            ScoreSpecTopic::Pitch,
            ScoreSpecTopic::Mix,
        ]);
        let headings = spec
            .content
            .lines()
            .filter(|line| line.starts_with("## "))
            .collect::<Vec<_>>();
        assert_eq!(
            headings,
            ["## 9. ミックスとオートメーション", "## 2. 音高とスケール"]
        );
    }
}
