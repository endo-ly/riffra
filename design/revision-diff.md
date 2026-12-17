# 版の差分

2つの版の曲の中身を比べ、何が変わったかを音楽の言葉で並べる。差分は、変わった小節の範囲と、リンク中の Project では元になった Score 上の位置を持つ。Desktop には履歴と差分の画面を作り、変わった範囲を色付けし、その範囲だけを再生できるようにする。

前提は [revision-history.md](revision-history.md) の版の履歴である。全体像は [collaborative-editing.md](collaborative-editing.md) を参照する。

## 1. 目的と範囲

| 項目   | 内容                                                                                                                                      |
| ------ | ----------------------------------------------------------------------------------------------------------------------------------------- |
| 目的   | 人と AI が、相手の変更を「どのトラックの、どの小節が、どう変わったか」で把握できるようにする                                              |
| 範囲   | 差分の計算（`riffra-core`）、Score 上の位置の付与（`riffra-runtime`）、命令 `history.diff`、Desktop の履歴の画面・色付け・範囲の再生、MCP |
| 範囲外 | 未反映の取り込み（[score-reflection.md](score-reflection.md)）、聴き比べ（[revision-audition.md](revision-audition.md)）                  |

差分は曲の中身だけを比べる。作業状態は比べない。

## 2. 差分の型

`riffra-core/src/domain/diff.rs` に置く。計算は純粋な関数で、ファイルも Score も読まない。

```rust
/// Changes from one song revision to another.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SongDiff {
    /// PPQ of every tick in this diff; it is the PPQ of the `to` revision.
    pub ppq: u32,
    pub changes: Vec<Change>,
    pub groups: Vec<ChangeGroup>,
}

#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub subject: ChangeSubject,
    pub kind: ChangeKind,
    /// Field-level changes of a modified subject; empty for added and removed subjects.
    pub fields: Vec<FieldChange>,
    /// Bar-aligned range the change is heard in.
    pub range: TickRange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
}

#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct FieldChange {
    /// camelCase field name, such as `gainDb` or `state`.
    pub field: String,
    #[ts(type = "unknown")]
    pub before: Option<serde_json::Value>,
    #[ts(type = "unknown")]
    pub after: Option<serde_json::Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct TickRange {
    pub start_tick: u64,
    pub end_tick: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ChangeSubject {
    Project,
    Timebase,
    Region { region_id: String, name: String },
    Harmony { start_tick: u64 },
    Track { track_id: String, name: String },
    Device { owner: DeviceOwner, device_id: String, name: String },
    Bus { bus_id: String, name: String },
    Send { send_id: String },
    Sidechain { send_id: String },
    MidiClip { track_id: String, clip_id: String, name: String },
    Note { track_id: String, before: Option<NoteValue>, after: Option<NoteValue> },
    MidiEvent { track_id: String, tick: u64, event: String },
    AudioClip { track_id: String, clip_id: String, name: String },
    Automation { lane_id: String, target: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DeviceOwner {
    Track { track_id: String },
    Bus { bus_id: String },
    Master,
}

/// One note in absolute ticks of the diff's PPQ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct NoteValue {
    pub start_tick: u64,
    pub duration_ticks: u64,
    pub pitch: u8,
    pub velocity: u8,
    pub channel: u8,
}

/// Changes shown together in a list.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ChangeGroup {
    pub track_id: Option<String>,
    pub range: TickRange,
    /// Indices into `SongDiff::changes`.
    pub changes: Vec<usize>,
    pub notes_added: usize,
    pub notes_removed: usize,
    pub notes_modified: usize,
}

/// Compares two song revisions.
pub fn diff_songs(from: &CreativeSession, to: &CreativeSession) -> SongDiff
```

VST の状態の変化は、`field = "state"`、`before`・`after` を `None` として出す。状態の中身は大きく、比べても人にも AI にも読めないためである。

## 3. 突き合わせの規則

### 3.1 時間の単位

2つの版の PPQ が違うときは、`from` の tick を `to` の PPQ に換算して比べる。換算は `timeline::rescale_tick` の丸めと同じにする。

### 3.2 対象ごとの対応付け

| 対象                       | 対応付け                                                                         | 比べる項目                                                                                 |
| -------------------------- | -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| Project                    | 1つ                                                                              | `project_name`、`settings.master_db`、`settings.mixdown`（終わり・フェード・マスタリング） |
| Timebase                   | 1つ                                                                              | `ppq`、`tempo_changes`、`time_signature_changes`                                           |
| Region                     | ID。残りは名前と開始位置が同じもの                                               | 名前、始点、終点                                                                           |
| Harmony                    | 開始 tick                                                                        | 和声のイベントの全項目                                                                     |
| Track                      | ID。残りは名前と種類が同じものが両方に1つずつだけあるとき                        | 名前、種類、音量、パン、Pan Law、出力先、外部音声の参照、`score_instrument`                |
| Device（音源・エフェクト） | 対応した持ち主ごとに ID。残りはプラグインのパス（内蔵音源は音源の ID）が同じもの | 種類と識別子、バイパス、パラメーターの値、状態                                             |
| Bus                        | ID。残りは名前と種類                                                             | 名前、種類、音量、パン、Pan Law                                                            |
| Send / Sidechain           | ID                                                                               | 全項目                                                                                     |
| MIDI クリップ              | ID                                                                               | 名前、トラック、開始、長さ、`muted`、`loop_enabled`                                        |
| 音符・MIDI イベント        | 3.3                                                                              | 3.3                                                                                        |
| 音声クリップ               | ID                                                                               | 全項目                                                                                     |
| オートメーション           | レーンの ID                                                                      | 対象、補間、点の列                                                                         |

- 一方にしかない対象は `Added` か `Removed`、両方にあって項目が違う対象は `Modified` とし、違う項目を `fields` に並べる
- `fields` の `before`・`after` は、その項目の値を `serde_json::to_value` したもの
- 対応しなかったトラックの音符は `Added`・`Removed` として出す。録音の記録は比べない

### 3.3 音符

トラックごとに、次の順で突き合わせる。

1. ID が対応した MIDI クリップの組ごとに、音符を**クリップの先頭からの位置**で集める。クリップを動かしても、音符の変化としては出ない
2. ID が対応しなかったクリップの音符は、トラックごとに**絶対位置**でまとめて集める
3. 1 と 2 の各集まりで、次の順に組にする。組になった音符は次の段に回さず、各段の中では位置の早い順に決める
   1. 位置・長さ・音高・強さ・チャンネルがすべて同じ → 変化なし
   2. 位置と音高が同じ → `Modified`（長さ・強さ・チャンネル）
   3. 位置と長さが同じで、音高が違う → `Modified`（音高）。候補が複数あれば、音高の差が最も小さいもの
   4. 音高と長さが同じで、位置の差が1拍（`ppq`）以内 → `Modified`（位置）。候補が複数あれば、位置の差が最も小さいもの
   5. 残り → `Added` / `Removed`
4. `NoteValue` は絶対位置で出す。`fields` は `startTick`・`durationTicks`・`pitch`・`velocity`・`channel` のうち違うもの

MIDI イベント（`events`）と音源の制御イベント（`instrument_control_events`）は、同じ集め方で、全項目が同じものだけを変化なしとし、残りを `Added` / `Removed` にする。`MidiEvent.event` は種類の名前（`controlChange` など）である。

音符はトラックごとに位置で並べてから突き合わせ、音符の数を N として O(N log N) に収める。

### 3.4 範囲

`Change.range` は、変化が聞こえる範囲を小節の境目にそろえたものである。

| 対象                                                   | 範囲の元                                                     |
| ------------------------------------------------------ | ------------------------------------------------------------ |
| 音符・MIDI イベント                                    | 前と後の音符の始点から終点まで（両方あれば両方を覆う）       |
| MIDI クリップ・音声クリップ                            | 前と後のクリップの範囲                                       |
| オートメーション                                       | 違う点のうち最初の点から最後の点まで。次の点があればそこまで |
| テンポ・拍子                                           | 変わった位置から、次の変更か曲の終わりまで                   |
| Region・Harmony                                        | 前と後の範囲                                                 |
| Track・トラックの Device                               | そのトラックのクリップがある範囲。クリップがなければ曲の全体 |
| Bus・Send・Sidechain・バスとマスターの Device・Project | 曲の全体                                                     |

- 曲の全体は、`0` から `to` の版の曲の終わりまで。曲の終わりは今の `render::entire_arrangement_end_tick` の規則で求める。この関数は `riffra-core` に移し、書き出しもそれを使う
- 始点はその小節の頭へ、終点は次の小節の頭へ広げる。小節は `to` の `ProjectTimebase` の `tick_to_musical_position` と `musical_position_to_tick` で求める
- 終点が曲の終わりを超えるときは曲の終わりで切る。ただし始点が曲の終わり以降（曲の後ろに足した音など）のときは切らず、終点をその変化の終点を含む小節の終わりにする

### 3.5 まとまり

`SongDiff.groups` は、画面に1行ずつ出す単位である。

- 同じトラックの音符・MIDI イベント・MIDI クリップの変化は、範囲が重なるか、あいだが1小節以内なら1つのまとまりにする
- それ以外の変化は、1つの変化を1つのまとまりにする
- まとまりの範囲は、含む変化の範囲を覆う最小の範囲
- `notes_added`・`notes_removed`・`notes_modified` は、含む音符の変化の数
- 並びは範囲の始点の順、同じならトラックの並び順

## 4. Score 上の位置

`riffra-runtime/src/score_yaml/locate.rs` に置く。

### 4.1 型

```rust
/// Where a note was written in the Score.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScoreLocation {
    /// Score field path, such as `melodies.theme`.
    pub path: String,
    pub line: usize,
    pub column: usize,
    pub spelling: Option<String>,
    /// Number of performed notes the same Score token produces.
    pub uses: usize,
}

/// A musical position in the Score form.
#[derive(Clone, Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ScorePosition {
    pub section: String,
    /// One-based occurrence of the section in the form.
    pub occurrence: usize,
    pub bar: usize,
    pub step: String,
}
```

### 4.2 付け方

| 付けるもの      | 条件                                                                            | 使う Score の本文 |
| --------------- | ------------------------------------------------------------------------------- | ----------------- |
| `ScorePosition` | `to` の版が `score_source` を持つ                                               | `to` の版の本文   |
| `ScoreLocation` | `from` の版の `origin` が `ScoreFile` で、変化が `Removed` か `Modified` の音符 | `from` の版の本文 |

`from` の版が Score から作られた版のときだけ、その音符が Score のどのトークンから生まれたかが確かである。そのため `ScoreLocation` はこの条件に限る。

- 本文は `score::compile` で解析する（音源の解決はしない）。結果は今の `LinkedScore` と同じく、本文で引ける控えに入れる
- tick の換算: 差分の tick（`SongDiff.ppq`）は、`score_yaml/export.rs` の `to_quarters(tick, SongDiff.ppq)` で四分音符の位置にし、`ticks(&quarters, plan.ticks_per_beat)` で解析結果の tick にする。割り切れないときは一致しないものとして扱う
- `ScorePosition`: 範囲の始点を解析結果の tick にし、それを含む `plan.sections` の出現を探す。`bar` は `bar_start_ticks` から、`step` は小節の頭からの位置を `EventSource.step` と同じ書式で表す。曲の外なら付けない
- `ScoreLocation`: 前の音符（`ChangeSubject::Note` の `before`）のトラックの `score_instrument` を楽器 ID とする。`plan.lanes` のうち、`lane.id` がその楽器 ID か、`plan.kit_members[lane.id]` がその楽器 ID であるレーンを候補にする。候補のレーンの `pattern.events` と `sources` を組にし（`score/mod.rs` の `zip` と同じ）、`MusicalEvent::Note` の `tick` と `note` が前の音符の位置と音高に一致する最初のものの `EventSource` を使う
- `uses` は、全レーンの `sources` のうち、`path` と `token_offset` が同じものの数。2以上なら、その音は共有されたパターンから生まれている

## 5. 命令

```text
HistoryDiff = "history.diff" (HistoryDiffParams) -> HistoryDiff, read, project;
```

版をディスクから読むことがあるので、Project の書き込み権を要する読み取り（`canonical_read_requires_project_writer` が `true`）にする。

```rust
pub struct HistoryDiffParams {
    pub from: RevisionRef,
    pub to: RevisionRef,
}

/// A revision named by number or by role.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RevisionRef {
    Number(RevisionNumber),
    Named(NamedRevision),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum NamedRevision {
    Head,
    ScoreBase,
    /// Only for `from`: the revision before `to` on the line.
    Previous,
}

pub struct HistoryDiff {
    pub from: RevisionMeta,
    pub to: RevisionMeta,
    pub ppq: u32,
    pub changes: Vec<LocatedChange>,
    pub groups: Vec<ChangeGroup>,
}

pub struct LocatedChange {
    #[serde(flatten)]
    pub change: Change,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub position: Option<ScorePosition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub location: Option<ScoreLocation>,
}
```

拒否する場合（`invalidRequest`、`details.kind`）:

| 場合                                                     | `kind`               |
| -------------------------------------------------------- | -------------------- |
| 番号の版が直線上にも `score_base` にもない               | `revisionNotFound`   |
| `ScoreBase` を指したが `score_base` がない               | `revisionNotFound`   |
| `to` に `Previous` を指した                              | `invalidRevisionRef` |
| `from` が `Previous` で、`to` が直線の先頭か直線上にない | `revisionNotFound`   |

CLI は `riffra history diff --from <ref> --to <ref>`（`ref` は数字か `head`・`score-base`・`previous`）。MCP は `history` ツールに `diff` を足し、説明文に、`from: "scoreBase", to: "head"` で score.yaml にまだない変更が Score 上の位置つきで得られることを書く。

## 6. Desktop

### 6.1 履歴の画面

下部の編集面に `History` タブを足す（`WorkspaceLowerArea.tsx` の `LOWER_TABS` の最後）。左に版の一覧、右に選んだ版の変更の一覧を並べる。

```text
┌ History ───────────────────────────────────────────────────────────────┐
│ Versions                         │ Changes  (#44 → #45)                 │
│ ● Current   Agent    14:32  ▸ 3  │ Bass        Bars 9–12   2 changed     │  [Listen]
│   score.yaml         14:20       │ Lead        Bars 17–20  1 added       │  [Listen]
│   You               14:05  ▸ 5  │ Tempo       Bars 33–end 120 → 124 BPM │  [Listen]
│   …                              │                                      │
│                    [Restore this version]                               │
└─────────────────────────────────────────────────────────────────────────┘
```

| 部分                   | 内容                                                                                                                                                                                                |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 版の一覧               | 新しい順。`history.list` から作る。`origin` が同じで続く版は1行にまとめて件数を出し、開くと1版ずつの行になる                                                                                        |
| 行の表示               | 送信元（`Person` → `You`、`Agent` → `Agent`、`ScoreFile` → `score.yaml`）、時刻。今の版に `Current`、`score_base` に `score.yaml` の印                                                              |
| 変更の一覧             | 選んだ行の差分のまとまり。1版の行なら `from = previous`、まとめた行なら、まとまりの最初の版の直前から最後の版まで。トラック名（なければ対象の名前）、`Bars a–b`、要約                               |
| 要約                   | 音符は `n added`・`n removed`・`n changed`。それ以外は対象と項目の前後（`Gain −6 → −4 dB`、`Instrument replaced`、`120 → 124 BPM`）。項目名と単位の表示は `model/change-label.ts` に1か所で定義する |
| `Restore this version` | 今の版以外の行を選んでいるときだけ出し、`history.restore` を呼ぶ                                                                                                                                    |
| 未読の印               | タブを開いていないあいだに `Person` 以外の版が積まれたら、タブに点を出す。開くと消える                                                                                                              |

### 6.2 色付け

変更の一覧の行を選ぶと、その範囲を画面で示す。選択を外すか、別のタブに移ると消す。

| 場所            | 示し方                                                                                                                                                            |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| タイムライン    | まとまりにトラックがあれば、そのトラックのレーンの範囲を帯で示す。なければ、ルーラーの範囲を帯で示す。色は `--color-status-warning` を `color-mix()` で薄めたもの |
| MIDI エディター | 開いているクリップがそのトラックのものなら、変わった後の音符を輪郭で強調し、消えた音符と動く前の音符を点線の輪郭で示す                                            |

### 6.3 範囲の再生

`Listen` は、ループ範囲をまとまりの範囲にしてループを有効にし、再生位置を範囲の始点に移して再生する。今ある作業状態とトランスポートの命令を順に呼び、新しい命令は作らない。

### 6.4 状態と置き場所

- `session/slices/history.ts` を足す。版の一覧、選んだ行、選んだまとまり、差分の結果（`from`・`to` の番号で引く控え）、未読の印を持つ。色付けは表示の状態であり、正準状態にも作業状態にも入れない
- `CanonicalStateChanged` で今の版の番号が変わったら、版の一覧を取り直す。差分は選んだ行が変わったときに `history.diff` で取る
- 画面は `features/history/`（`HistoryPanel`、`RevisionList`、`ChangeList`、`model/revision-rows.ts`、`model/change-label.ts`、`hooks/useChangeHighlight.ts`）に置く。タイムラインと MIDI エディターは、`history` の選んだまとまりを読んで色付けを描く

## 7. モジュール構成

```text
crates/riffra-core/src/domain/diff.rs             # 新規。2・3章。曲の終わりの求め方もここへ移す
crates/riffra-runtime/src/score_yaml/locate.rs    # 新規。4章
crates/riffra-runtime/src/dispatcher/canonical.rs # history.diff
crates/riffra-runtime/src/api/…                   # 5章の型
apps/cli/src/args.rs                              # history diff
apps/cli/src/mcp/tools.rs                           # history ツールの diff
apps/desktop/src/features/history/                # 6章
apps/desktop/src/session/slices/history.ts
```

曲の終わりの求め方を `riffra-core` へ移したら、`render` の元の関数は消し、移した先を使う。

## 8. 不変条件

- `diff_songs(a, a)` は変化を返さない
- `diff_songs(a, b)` の `Added` と `diff_songs(b, a)` の `Removed` は、同じ対象の集まりになる（PPQ が同じとき）
- 変化の範囲はすべて小節の境目にそろい、始点は終点より前
- MIDI クリップを動かしただけの差分は、音符の変化を含まない

## 9. テスト

| 置き場所                  | 観点                                                                                                                                                                                                                                                                                                 |
| ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `domain/diff.rs`          | 3.3 の各段（強さだけ、音高だけ、位置だけ、足した・消した）。クリップを動かしても音符の変化が出ない。ID の違うクリップどうしは絶対位置で比べる。PPQ が違う版どうし。ID の違うトラックが名前と種類で対応する。範囲が小節にそろい、テンポの変化は次の変更まで、ミキサーの変化は曲の全体。まとまりの条件 |
| `score_yaml/locate.rs`    | 共有された旋律の音を直すと `uses` が出現の数になる。キットの部品の音がキットのトラックから見つかる。`ScorePosition` がセクション・出現・小節・step を返し、曲の外では付かない                                                                                                                        |
| `dispatcher/canonical.rs` | `RevisionRef` の解決と 5章の拒否                                                                                                                                                                                                                                                                     |
| Desktop `src/test/`       | 続く版のまとめ、要約の文言、`Listen` がループと再生位置を設定して再生する、新しい版で未読の印が付く                                                                                                                                                                                                  |

## 10. ドキュメント

永続するドキュメントには、この設計書の型や規則を写さず、使う人に必要なことだけを書く。

- `docs/ui-design.md`: 画面の全体像と下部の編集面に `History` タブを足し、色付けと `Listen` を説明する
- `docs/mcp.md`: `history.diff` の使いどころ
- `agents/skills/riffra-headless/SKILL.md`: `history.diff` の使いどころと、人の変更を確かめるときは `history.diff` を使うこと

## 11. 対象外

- 作業状態の差分
- VST の状態の中身の差分（変わったかどうかだけを出す）
- 3つ以上の版の比較
- 差分の一部だけを採用する操作

## 12. 禁止事項

- 音符の ID で突き合わせること
- 差分を保存すること、差分のために版を書き換えること
- 色付けを正準状態や作業状態に入れること

## 13. コミットの分け方

1. `feat(core): compare song revisions`（2・3章）
2. `feat(runtime): locate changes in the score`（4章）
3. `feat: add the history diff command`（5章、CLI、MCP、TS 型）
4. `feat(desktop): show revisions and their changes`（6.1、6.4）
5. `feat(desktop): highlight and listen to changes`（6.2、6.3）
6. `docs: describe revision diffs`（10章）
