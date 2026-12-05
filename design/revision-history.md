# 版の履歴

Project の曲の中身を版として積む1本の履歴を作る。今のメモリの Undo/Redo と、保存の世代（`generations/`）は、この履歴に置き換える。あわせて、曲の中身と作業状態を型として分け、score.yaml と一致した版を履歴の中で指す。

全体像は [collaborative-editing.md](collaborative-editing.md) を参照する。

## 1. 目的と範囲

| 項目   | 内容                                                                                                                                                                           |
| ------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 目的   | 曲の中身の変更を、誰が・何で変えたかとともに版として残す。版はディスクに残り、Undo・Redo・任意の版への復元に使う                                                               |
| 範囲   | 曲の中身と作業状態の分離、版と履歴、保存の形式と復旧、score base とファイル監視、score.yaml の書き戻し、素材の参照と削除、送信元の記録                                         |
| 範囲外 | 差分（[revision-diff.md](revision-diff.md)）、リンク中の画面編集の受け付け（[score-reflection.md](score-reflection.md)）、試聴（[revision-audition.md](revision-audition.md)） |

この設計書の範囲では、リンク中の Project で Score が持つ部分を画面から直す編集は、今と同じく拒否する（`ensure_score_owned`）。ただし、Undo・Redo・版の復元は拒否しない。これらで Project は未反映になりうる。

## 2. 曲の中身と作業状態

### 2.1 原則

- 書き出す音と曲の構造は**曲の中身**であり、`CreativeSession` に置く。版に入る
- 確認・録音・表示のための一時的な設定は**作業状態**であり、`WorkState` に置く。版に入らず、Undo・Redo・版の復元・試聴で変わらない

### 2.2 項目の移動

次の項目を `CreativeSession` から外し、`WorkState` へ移す。ここに挙げない項目は `CreativeSession` に残る。

| 今の場所          | 項目                                                                             | 移動先                       |
| ----------------- | -------------------------------------------------------------------------------- | ---------------------------- |
| `Track`           | `muted`、`solo`、`armed`、`monitoring`、`color`、`audio_input`、`midi_input`     | `WorkState.tracks[track_id]` |
| `MixBus`          | `muted`、`solo`                                                                  | `WorkState.buses[bus_id]`    |
| `Arrangement`     | `loop_range`、`punch_range`、`markers`                                           | `WorkState`                  |
| `SessionSettings` | `loop_enabled`、`count_in_beats`、`metronome_enabled`、`metronome_sound`、`note` | `WorkState`                  |
| `MixdownSettings` | `tail_seconds`、`sample_rate`、`block_size`                                      | `WorkState.render`           |

`CreativeSession` に残る主な項目は、テンポ・拍子・PPQ、構成（`regions`）、和声、トラック（名前・種類・音量・パン・Pan Law・音源・エフェクト・出力先・外部音声の参照・`score_instrument`）、バス（名前・種類・音量・パン・Pan Law・エフェクト）、センド、サイドチェイン、MIDI と音声のクリップ（`muted`・`loop_enabled` を含む）、オートメーション、録音の記録（`recording_sessions`・`recording_passes`・`takes`）、`master_db`、書き出しの終わり・フェード・マスタリングの目標、`project_name`、`score_source` である。

### 2.3 `WorkState`

`riffra-core/src/domain/work.rs` に置く。

```rust
/// Settings for listening, recording, and display that are not part of the song.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkState {
    /// PPQ in which the ticks of this state are expressed.
    pub ppq: u32,
    pub loop_range: TimelineLoopRange,
    pub loop_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub punch_range: Option<TimelinePunchRange>,
    pub markers: Vec<Marker>,
    pub count_in_beats: u8,
    pub metronome_enabled: bool,
    pub metronome_sound: MetronomeSound,
    pub note: String,
    pub render: RenderConditions,
    /// Per-Track work state; a Track without an entry uses `TrackWork::default()`.
    pub tracks: BTreeMap<String, TrackWork>,
    /// Per-Bus work state; a Bus without an entry uses `BusWork::default()`.
    pub buses: BTreeMap<String, BusWork>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TrackWork {
    pub muted: bool,
    pub solo: bool,
    pub armed: bool,
    pub monitoring: MonitoringState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub audio_input: Option<AudioInputRoute>,
    pub midi_input: MidiInputRoute,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct BusWork {
    pub muted: bool,
    pub solo: bool,
}

/// Execution conditions of an offline render that the song does not define.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RenderConditions {
    pub tail_seconds: f64,
    pub sample_rate: Option<u32>,
    pub block_size: Option<u32>,
}
```

- `MonitoringState` に `Default`（`Off`）を付ける。`TrackWork::default()` は、今の `Track::audio` が作る値（すべて `false`、`Off`、色なし、入力なし、`MidiInputRoute::default()`）と同じになる
- `RenderConditions` と、`WorkState` のほかの項目の既定値は、今の `MixdownSettings::default()` と `SessionSettings` の既定値と同じにする

| メソッド                                                                       | 内容                                                                                                                       |
| ------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------- |
| `WorkState::for_song(session: &CreativeSession) -> Self`                       | 既定の作業状態を作る。`ppq` は `session.arrangement.timebase.ppq`、`loop_range` は今の `Arrangement` の既定と同じ値        |
| `track(&self, id: &str) -> TrackWork`                                          | エントリがあればその複製、なければ既定値                                                                                   |
| `track_mut(&mut self, id: &str) -> &mut TrackWork`                             | エントリがなければ既定値で作ってから返す                                                                                   |
| `bus(&self, id: &str) -> BusWork` / `bus_mut`                                  | トラックと同じ                                                                                                             |
| `rescale_to(&mut self, ppq: u32) -> Result<(), DomainError>`                   | `ppq` が違えば、`loop_range`・`punch_range`・`markers` の tick を `timeline::rescale_tick` で換算し、`self.ppq` を更新する |
| `validate_and_normalize(self, song: &CreativeSession) -> Result<Self, String>` | 下の規則で検証する                                                                                                         |
| `retain_ids(&mut self, ids: &BTreeSet<String>)`                                | `tracks` と `buses` から、`ids` にない ID のエントリを消す                                                                 |

`validate_and_normalize` の規則:

- `self.ppq == song.arrangement.timebase.ppq` でなければエラー（呼び出し側が先に `rescale_to` する）
- 今 `Track`・`Arrangement`・`SessionSettings`・`MixdownSettings` の検証にある、移動した項目の規則をここへ移す（`count_in_beats` は 0〜8、`note` は 16,384 文字で切る、`tail_seconds` は有限で 0 以上、`sample_rate`・`block_size` は 0 でない、範囲の始点は終点より前、など）。移した規則は元の場所から消す
- `tracks` と `buses` のうち、`song` にない ID のエントリは検証しない（残しておく）。`song` にある ID のエントリだけ、トラックの種類との整合を検証する（音声入力は音声トラックだけ、など今の規則のまま）

`song` にない ID のエントリを残すのは、トラックを消して Undo したときに、色や入力の設定を戻すためである。残ったエントリは 5.5 の掃除で消える。

### 2.4 曲の中身から消える処理

- `Arrangement::rescale_ticks` から `loop_range`・`punch_range`・`markers` の換算を外す。`WorkState::rescale_to` が受け持つ
- `CreativeSession::score_owned_difference_from` は、作業状態の項目が型から消えるので、それらを除く比較が不要になる。4.2 で定義し直す
- Score の取り込み・再構築（`score_yaml/import.rs`）で、前のトラックから作業状態の項目を引き継いでいる処理を消す。トラック ID が保たれれば、作業状態はそのまま当たる

## 3. 版と履歴

### 3.1 型

`riffra-core/src/domain/revision.rs` に置く。

```rust
/// Number of one revision, unique within its Project and never reused.
pub type RevisionNumber = u64;

/// Who made a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    /// Desktop, including plugin editors and recording.
    Person,
    /// MCP and CLI.
    Agent,
    /// Built from the linked Score file.
    ScoreFile,
}

/// The source of one commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitSource {
    pub origin: Origin,
    /// Control command name or internal operation name, such as `track.update`.
    pub action: String,
    /// Commits with the same key may be merged into one revision.
    pub coalesce: Option<String>,
}

/// Metadata of one revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RevisionMeta {
    pub number: RevisionNumber,
    pub created_at_ms: u64,
    pub origin: Origin,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub coalesce: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_name: Option<String>,
}

/// The linear revision history of one Project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HistoryIndex {
    /// Revisions on the line, oldest first.
    pub entries: Vec<RevisionMeta>,
    /// Index of the head revision in `entries`.
    pub cursor: usize,
    /// Revision whose Score body matches the linked Score file.
    pub score_base: Option<RevisionMeta>,
    pub next_number: RevisionNumber,
}

pub const HISTORY_LIMIT: usize = 200;
pub const COALESCE_WINDOW_MS: u64 = 1_500;
pub const CACHED_REVISION_RADIUS: usize = 20;
```

`action` に入れる操作名:

| 確定                                  | `origin`     | `action`                                        | `coalesce`                   |
| ------------------------------------- | ------------ | ----------------------------------------------- | ---------------------------- |
| Control Command                       | 要求の送信元 | 命令名（`track.update` など）                   | なし                         |
| VST の画面の状態の保存                | `Person`     | `plugin.state`                                  | `plugin:{owner}:{device_id}` |
| 録音の確定                            | `Person`     | `recording.finalize`                            | なし                         |
| その他の Host 内部の確定              | `Person`     | その処理の名前                                  | なし                         |
| score.yaml の取り込み・再構築・リンク | `ScoreFile`  | `score.import` / `score.rebuild` / `score.link` | なし                         |
| 版の復元                              | 要求の送信元 | `history.restore`                               | なし                         |
| 新しい Project                        | 要求の送信元 | `project.create` / `project.import`             | なし                         |

### 3.2 確定の手順

`AppCore` の確定は次の順に行う。

1. 今の曲の中身と作業状態を複製し、編集を当てる
2. 曲の中身を `validate_and_normalize` し、作業状態を `rescale_to(曲の PPQ)` してから `validate_and_normalize(&曲)` する
3. 曲の中身が変わったか（今の `is_unchanged` と同じく `arrangement.revision` を無視して比べる）と、作業状態が変わったかを判定する。どちらも変わらなければ何もしない（sequence も進めない）
4. 曲の中身が変わったときだけ、`ensure_score_owned`（1章）と新しい参照の確認（6.1）を通し、版を積む（3.3）
5. 保存する（5.3 の順序）
6. スナップショットを差し替え、sequence を1つ進める

作業状態だけが変わった確定は、版を積まない。`work.json` だけを保存し、sequence は進める。

### 3.3 版の積み方

曲の中身が変わったときの `HistoryIndex` の更新:

1. `cursor` より後ろのエントリ（Redo 側）を直線から外す
2. 新しい `RevisionMeta` を作る。`number` は `next_number`、`created_at_ms` は今の時刻、`project_name` は曲の中身の値。`next_number` を1つ進める
3. 今の版（`entries[cursor]`）が次の**すべて**を満たすとき、今の版を直線から外す（まとめ）
   - 今の版の `coalesce` が `Some` で、新しい版の `coalesce` と等しい
   - 今の版の `origin` が新しい版と等しい
   - 新しい版の `created_at_ms` − 今の版の `created_at_ms` ≤ `COALESCE_WINDOW_MS`
   - 今の版が `score_base` ではない
4. 新しい版を末尾に足し、`cursor` を末尾にする
5. `entries.len() > HISTORY_LIMIT` なら、先頭から外して `HISTORY_LIMIT` 個にする（`cursor` も同じ数だけ減らす）
6. 新しい版の曲の中身が `score_source.path` を持たなければ、`score_base` を `None` にする

直線から外れた版のファイルは、`score_base` でなければ保存のときに消す（5.5）。

### 3.4 Undo・Redo・復元

| 操作                      | 内容                                                                                                                                                              |
| ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Undo                      | `cursor == 0` なら `HistoryEmpty`。`entries[cursor - 1]` の曲の中身を読み、`cursor` を1つ戻す。作業状態は `rescale_to(戻した版の PPQ)` するだけで、ほかは変えない |
| Redo                      | `cursor == entries.len() - 1` なら `HistoryEmpty`。Undo の逆                                                                                                      |
| 復元（`history.restore`） | 指定の版（直線上の版か `score_base`）の曲の中身を読み、それを内容とする**新しい版**を 3.3 の手順で積む。直線は分岐しない                                          |

- Undo・Redo は版を積まない。`history.json` の `cursor` だけを保存する
- Undo・Redo・復元は `ensure_score_owned` と新しい参照の確認を通さない。リンク中の Project でも、Score が持つ部分を戻せる。結果として未反映になりうる（4.3）
- 読んだ曲の中身は `validate_and_normalize` する。失敗したら操作を拒否し、`cursor` を変えない

### 3.5 メモリに置く版

`application/history.rs` の `History` が、`HistoryIndex` と、版の曲の中身の控え（`Arc<CreativeSession>`）を持つ。

- 控えを持つのは、`cursor` の前後 `CACHED_REVISION_RADIUS` 個の範囲の版と、`score_base` の版だけ
- 範囲から外れた版の控えは捨てる。必要になったら `ProjectStorage::read_revision` で読む
- 控えの `Arc` は、`CanonicalSnapshot` と共有する。同じ版を二重に持たない

### 3.6 `AppCore` の形

```rust
pub struct CanonicalSnapshot {
    pub session: Arc<CreativeSession>,
    pub work: Arc<WorkState>,
    pub sequence: u64,
}

pub struct CanonicalState {
    pub project_id: String,
    pub session: CreativeSession,
    pub work: WorkState,
    pub sequence: u64,
    pub history: HistoryState,
}

pub struct HistoryState {
    pub can_undo: bool,
    pub can_redo: bool,
    pub head: RevisionMeta,
    pub score_base: Option<RevisionMeta>,
    /// Whether the Score-owned part of the head differs from the score base.
    pub unreflected: bool,
}
```

| `AppCore` の関数                                                                                                   | 内容                                                            |
| ------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------- |
| `open(project_id, loaded: LoadedProject, sequence) -> Self`                                                        | 読み込んだ履歴・今の版・作業状態から作る                        |
| `commit(storage, source, edit: impl FnOnce(&mut CreativeSession, &mut WorkState) -> Result<(), ApplicationError>)` | 3.2                                                             |
| `commit_prepared(storage, source, prepared)`                                                                       | 今の `commit_prepared` と同じ確認のあと、`commit` と同じ手順    |
| `commit_merged(storage, source, base, candidate, merge)`                                                           | 今と同じ合成のあと、`commit` と同じ手順                         |
| `commit_score(storage, candidate: CreativeSession, action: &str)`                                                  | 4.4。`origin` は `ScoreFile`。`ensure_score_owned` を通さない   |
| `adopt_head_as_score_base(storage)`                                                                                | `score_base` を今の版にする（4.4・4.6）                         |
| `undo(storage)` / `redo(storage)` / `restore(storage, source, number)`                                             | 3.4                                                             |
| `history_index(&self) -> &HistoryIndex`                                                                            | `history.list` の出力に使う                                     |
| `revision(storage, number) -> Result<Arc<CreativeSession>, ApplicationError>`                                      | 控えか `read_revision` から版の曲の中身を返す。差分と試聴が使う |

- `PreparedSession` は曲の中身と作業状態の両方を持つ形にする
- `Application` は `CommitSource` を持ち、すべての編集の確定にそれを渡す。`AppCore::application(storage, source)` で作る。今 `Application` の各メソッドが `self.core.commit(self.storage, |session| ...)` で確定している箇所は、曲の中身と作業状態の両方を受け取る形に書き換え、作業状態の項目を変えるメソッド（トラックのミュート・ソロ・録音待機・モニター・色・入力、バスのミュート・ソロ、ループ・パンチ・マーカー、メトロノーム、カウントイン、メモ、書き出しの条件）は `WorkState` を変える

### 3.7 ポート

`riffra-core/src/ports/mod.rs` の `SessionStorage` を、次の `ProjectStorage` に置き換える。

```rust
/// Durable storage for the revisions and work state of one Project.
pub trait ProjectStorage: Send + Sync {
    /// Writes one new immutable revision document.
    fn write_revision(&self, meta: &RevisionMeta, session: &CreativeSession) -> Result<(), PortError>;
    /// Reads one revision document that is on the line or is the score base.
    fn read_revision(&self, number: RevisionNumber) -> Result<CreativeSession, PortError>;
    /// Atomically replaces the history index; this is the persistence point of a revision.
    fn write_history(&self, index: &HistoryIndex) -> Result<(), PortError>;
    /// Atomically replaces the work state.
    fn write_work(&self, work: &WorkState) -> Result<(), PortError>;
    /// Rejects references that `candidate` adds to `previous` and that are not registered.
    fn check_new_references(&self, previous: &CreativeSession, candidate: &CreativeSession) -> Result<(), PortError>;
}
```

テスト用の保存先は、メモリに持つ `ProjectStorage` の実装1つにまとめ、`riffra-core` のテストで共有する。今 `app.rs`・`mixer.rs`・`music/mod.rs`・`music/harmony.rs`・`music/phrase.rs`・`arrangement/mod.rs` のテストにある `SessionStorage` の実装は消す。

## 4. score.yaml との関係

### 4.1 リンクの判定

Project がリンクしているかは、今の版の `score_source.path` が `Some` かで決める。今と同じである。`score_base` はリンクしているときだけ意味を持つ。

### 4.2 Score が持つ部分

`CreativeSession::score_owned_difference(&self, other) -> Option<&'static str>` を、次の定義に置き換える。

- 比べるのは、曲の中身のうち次を**除く**すべての項目
  - `session_id`、`updated_at_ms`、`arrangement.revision`
  - `score_source`
  - `arrangement.recording_sessions`、`arrangement.recording_passes`、`arrangement.takes`
- 違う項目があれば、その項目のパス（`arrangement.tracks` など）を返す

MIDI クリップの `muted`・`loop_enabled` は、音声クリップと同じく比較の対象になる。

### 4.3 未反映

`HistoryState.unreflected` は次のとおり求める。

- リンクしていない、または `score_base` が `None` なら `false`
- それ以外は、`score_base` の版と今の版で `score_owned_difference` が `Some` なら `true`

`AppCore` は、`score_base` の版の控えを常に持つ（3.5）ので、確定のたびに読み込みなしで求められる。

### 4.4 Score からの確定

`commit_score(storage, candidate, action)`:

1. 候補を `validate_and_normalize` し、新しい参照の確認（6.1）を通す。作業状態は `rescale_to` だけ行う
2. 候補が今の版と同じ（3.2 の判定）なら、版を積まない。`score_base` を今の版にする
3. 違えば、`origin = ScoreFile` の版を 3.3 の手順で積み、`score_base` をその版にする

再構築（`project.rebuild-score`）、ファイル監視からの同期、`project.import-score`、`project.export-score --link` は、どれも `commit_score` で確定する。

`ScoreOutcome::candidate` が `None`（Score が何も変えない）を返したときも、今の版が `score_base` でなければ `adopt_head_as_score_base` を呼ぶ。

### 4.5 ファイル監視

`host/score_watch.rs` の判定を次に置き換える。判定は公開済みのスナップショット（今の版、`score_base` の本文、未反映かどうか）とファイルの本文で行う。同期の状態を変えるときと再構築するときは、`ProjectCell::try_write` を取ってから同じ判定をやり直し、結果が変わらないときだけ行う。取れなければその回は何もしない。`project.restore-score` の書き込みの途中に、古い判定で状態を変えないためである。

`ProjectSnapshot` に、リンク中だけ `score_link: Option<ScoreLinkView>`（リンク先のパス、`score_base` の本文 `Arc<str>`、未反映かどうか）を足し、公開のたびに作る。

| 条件                                                            | 状態（`ScoreSyncState`） | 動作                                    |
| --------------------------------------------------------------- | ------------------------ | --------------------------------------- |
| リンクしていない                                                | `Unlinked`               | なし                                    |
| ファイルを読めない                                              | `Failed`                 | 今と同じ診断                            |
| ファイルの本文 = `score_base` の本文、かつ未反映でない          | `Synced`                 | なし                                    |
| ファイルの本文 = `score_base` の本文、かつ未反映                | `Unreflected`            | なし                                    |
| ファイルの本文 ≠ `score_base` の本文、かつ未反映でない          | `Reading` → 同期         | 今と同じく 500ms 安定を待ち、再構築する |
| ファイルの本文 ≠ `score_base` の本文、かつ未反映                | `Held`                   | 再構築しない                            |
| リンクしているが `score_base` が `None`（5.4 の復旧で起きうる） | `Held`                   | 再構築しない                            |

- `ScoreSyncState` に `Unreflected` と `Held` を足す
- 録音中に同期を待つ規則、失敗した本文を繰り返さない規則は今のまま

### 4.6 score.yaml の書き戻し（`project.restore-score`）

今の版の score.yaml の本文を、リンク先のファイルに書き戻し、今の版を `score_base` にする。Undo で Score の版を戻したあと、score.yaml もそろえるための操作である。

使える条件（満たさなければ `invalidRequest` で拒否し、`details.kind` に理由を入れる）:

| 条件                                                                 | 満たさないときの `kind`             |
| -------------------------------------------------------------------- | ----------------------------------- |
| リンクしている                                                       | `scoreUnlinked`                     |
| 今の版の `origin` が `ScoreFile`                                     | `headNotFromScore`                  |
| 今の版が `score_base` ではない                                       | `scoreAlreadySynced`                |
| ファイルの本文が `score_base` の本文と同じ（外で書き換わっていない） | `scoreFileChanged`                  |
| 録音中でない                                                         | 今の `ensure_recording_idle` と同じ |

手順（Project の書き込み権を持ったまま行う）:

1. 今の版の `score_source.yaml` を本文として、`score_yaml/import.rs` の再構築を**ファイルを読まずに**実行する（`previous` は今の版）。`ScoreOutcome::changed` または `inputs_changed` が `true` なら、`scoreDependenciesChanged` で拒否する。参照ファイル（`states/`・`audio/`・外部楽器）が版を作ったときから変わっていると、同じ本文でも違う音になるためである。再構築が準備した素材は捨てる
2. `fs_atomic` の原子置換でファイルを書く
3. `adopt_head_as_score_base` を呼ぶ
4. Score の同期状態を `Synced` にして通知する

`import.rs` の `RebuildInput` に `text: Option<&str>` を足す。`Some` のときは、パスのファイルを読まずにその本文を解析する。相対パスの基準は今と同じくパスのフォルダである。

```text
ProjectRestoreScore = "project.restore-score" (EmptyParams) -> ScoreRestore, project;
```

```rust
pub struct ScoreRestore {
    pub path: String,
    /// Revision that became the score base.
    pub revision: RevisionNumber,
}
```

### 4.7 Score を作り直して未反映を捨てる

未反映や `Held` のときに `project.rebuild-score` を呼ぶと、今と同じくファイルから作り直し、4.4 で確定する。これが「score.yaml に合わせ直す」操作である。拒否しない。捨てた変更は履歴に残り、Undo で戻せる。

## 5. 保存

### 5.1 ディスクの構成

```text
projects/<project-id>/
├─ history.json            # 履歴の索引（永続化点）
├─ work.json               # 作業状態
├─ revisions/
│  └─ <number>.json        # 版の文書。書いた後は変えない
└─ blobs/
   └─ <sha256>.bin         # VST の状態と Score の本文
```

### 5.2 文書の形

すべての文書に `schemaVersion: 4` を付ける。読み書きは `riffra-core/src/domain/session/document.rs` が持つ。

| 文書                    | 形                                                                                                                                                                                             |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 版 `revisions/<n>.json` | `{"schemaVersion": 4, "meta": RevisionMeta, "session": CreativeSession}`                                                                                                                       |
| 作業状態 `work.json`    | `{"schemaVersion": 4, "work": WorkState}`                                                                                                                                                      |
| 索引 `history.json`     | `{"schemaVersion": 4, "history": HistoryIndex, "revisions": {"<number>": {"blobs": ["<sha256>", ...], "ids": ["<track or bus id>", ...]}}}`                                                    |
| 持ち出し用 `.riffra`    | パッケージ内のセッション文書を `{"schemaVersion": 4, "session": CreativeSession, "work": WorkState}` にする。素材の参照は今のまま。`blobs` は使わず、VST の状態と Score の本文は文書の中に持つ |

- 版の文書の中では、`Vst3Plugin.state_data` と `ScoreSource.yaml` は**必ず** `sha256:<hex>` の参照である。読み込むときは必ず `blobs/` から戻す
- `ScoreSource.yaml` の型を `Arc<str>` にする。版の控えどうしで本文を共有するためである
- `history.json` の `revisions` は、版ごとに、その版が参照する blob のハッシュ（`blobs`）と、その版にあるトラックとバスの ID（`ids`）を持つ。Host が版を書くときに記録し、掃除（5.5）に使う。掃除のために版の文書を読み直さないためである

### 5.3 書き込みの順序

1. 版を積むなら、`blobs/` に新しい blob を書き、`revisions/<n>.json` を書く（一時ファイルに書いてから名前を変える）
2. 作業状態が変わったなら、`work.json` を原子置換する
3. 版を積んだ、または `cursor`・`score_base` が変わったなら、`history.json` を原子置換する
4. 掃除（5.5）

`history.json` の置換が永続化点である。1 の後で止まった場合は、索引にない版のファイルが残るだけで、次に開いたときに消える。2 の後で止まった場合は、作業状態の `ppq` と今の版の PPQ が食い違いうるが、読み込み時の `rescale_to` で直る。

保存の前の空き容量の確認（今の `ensure_storage_capacity`）は、版の文書の大きさで行う。同じ Project への保存は今と同じくロックで直列にする。

### 5.4 読み込みと復旧

`riffra-host` の `ProjectFiles::load` は次の順に行う。

1. `history.json` を読む。読めなければ、`revisions/` の文書の `meta` を番号順に並べて索引を作り直す（`HISTORY_LIMIT` を超える分は古い方を外す）。`cursor` は最新の版、`score_base` は `origin = ScoreFile` の最新の版（なければ `None`）、`next_number` は最大の番号 + 1。`revisions` は各版の文書から作り直す（`blobs` は今の `plugin_state_store.rs` の `collect_references` と同じ方法で集め、`ids` は文書のトラックとバスから集める）。`recovered = true`
2. 今の版を読み、`validate_and_normalize` する。失敗したら、直線を古い方へたどり、最初に読める版を今の版にして `cursor` を合わせる。`recovered = true`。どの版も読めなければ、今と同じく読み込みの失敗として扱う（ファイルは消さない）
3. `work.json` を読む。`rescale_to(今の版の PPQ)` してから `validate_and_normalize` する。読めないか失敗したら `WorkState::for_song(今の版)` を使う
4. 掃除（5.5）

- 参照する素材が登録されていない、またはファイルがないことは、読み込みの失敗にしない。今の欠落の仕組み（`missing::collect_missing`）で欠落として報告する
- 読み込みの結果は `LoadedProject { index, head, work, recovered }` とする

### 5.5 掃除

`write_history` のあと、Host は次を消す。失敗しても確定は失敗にしない（今の blob の掃除と同じく警告を記録する）。

- `revisions/` のうち、直線上にも `score_base` にもない版のファイル（あわせて `history.json` の `revisions` のエントリも消す）
- `blobs/` のうち、残る版の `blobs` のどれにも含まれない blob
- `work.json` の `tracks`・`buses` のうち、残る版の `ids` のどれにも含まれない ID のエントリ（`retain_ids`）。版が直線から外れたときだけ行い、消すエントリがあれば `work.json` を書き直す

### 5.6 新しい Project

`ProjectStore::create`、`create_from_session`、`.riffra` と Score YAML の取り込みは、版1（3.1 の表の `action`）、`work.json`（パッケージなら中の作業状態、それ以外は `WorkState::for_song`）、`history.json` を、5.3 と同じ順で書く。Score YAML の取り込みでは `score_base` を版1にする。

### 5.7 Project 一覧の要約

要約（今 `session.json` の先頭を読んでいる `summary`）は、`history.json` の今の版の `RevisionMeta`（`project_name`・`created_at_ms`）から作る。

## 6. 素材の参照と削除

### 6.1 新しい参照の確認

今 `SessionStore::save` が行っている「すべての参照が登録済みであること」の確認を、「**新しく増えた**参照が登録済みであること」に変える（`ProjectStorage::check_new_references`）。`commit`・`commit_prepared`・`commit_merged`・`commit_score` が版を積む前に呼ぶ。Undo・Redo・復元では呼ばない。過去の版が消された素材を参照していても、そこから編集を続けられるようにするためである。

### 6.2 書き出しの削除

`render/history.rs` の `delete_render` が削除を拒否する条件を、次だけにする。

- 全 Project の**今の版**が参照している（`ProjectFiles::head_session` で読む）
- 録音の参照（今の `recording::referenced_asset_ids`）
- 書き出しに依存する素材（今の `render_asset_dependents`）

過去の版だけが参照していた書き出しは消せて、その版を開くと欠落として扱われる。

## 7. 命令と通知

### 7.1 送信元

`riffra-control` の `ControlRequest` に送信元を足す。

```rust
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestOrigin {
    Person,
    Agent,
}

pub struct ControlRequest {
    pub request_id: String,
    pub origin: RequestOrigin,
    pub command: String,
    pub expected_project_id: Option<String>,
    pub params: Value,
}
```

- `origin` は必須。ない要求は拒否する
- `ControlRequest::new` と `ControlCommand::into_request` は `origin` を引数で受け取る
- Desktop（`host_connection.rs` の `dispatch`）は `Person`。CLI（Standalone・`--attach`・対話）と MCP は `Agent`
- Host の中で要求を作り直して再送する箇所（`dispatcher/mod.rs`、`dispatcher/music.rs`、`host/project.rs`）は、元の要求の `origin` を引き継ぐ
- Host は `RequestOrigin` を `Origin` に写し、命令名を `action` にした `CommitSource` を作る

### 7.2 書き込み権

`ProjectCell::write` と `try_write` は `CommitSource` を受け取り、`ProjectWriter` が持つ。`ProjectWriter::commit` はそれを `AppCore::application(storage, source)` に渡す。`SessionContext` も `CommitSource` を持ち、後から書き込み権を取るときに使う。Host 内部の書き込み（`host/persistence.rs`、`recording/application.rs`、`host/score_watch.rs` など）は、3.1 の表の値を渡す。

### 7.3 命令の変更

| 命令                            | 変更                                                                                                  |
| ------------------------------- | ----------------------------------------------------------------------------------------------------- |
| `history.list`                  | 足す。`(EmptyParams) -> HistoryList, read, project`                                                   |
| `history.restore`               | 足す。`(HistoryRestoreParams { revision: RevisionNumber }) -> ArrangementMutation, mutation, project` |
| `history.undo` / `history.redo` | 3.4 の意味に変わる。形は今のまま                                                                      |
| `project.restore-score`         | 足す（4.6）                                                                                           |
| `history.get`                   | 消す                                                                                                  |
| `project.restore-generation`    | 消す                                                                                                  |
| 作業状態を変える命令            | 形は今のまま。`Application` の中で `WorkState` を変える                                               |

```rust
pub struct HistoryList {
    /// Revisions on the line, oldest first.
    pub entries: Vec<RevisionMeta>,
    pub head: RevisionNumber,
    pub score_base: Option<RevisionMeta>,
}
```

### 7.4 正準状態と通知

- `CanonicalState` は 3.6 の形になる。`CanonicalStateChanged` もこの形で届く
- `ProjectActivationResult` は、復旧したかどうかを `recovered` で持つ
- `ScoreSyncStatus.updated_at_ms` は今のまま今の版の `updated_at_ms` を使う

### 7.5 実行と書き出し

- `execution::project_session`・`project`・`resolve` は `(&CreativeSession, &WorkState)` を受け取る。ミュート・ソロ・モニター・入力は `WorkState` から読む
- トランスポート（ループ・パンチ・メトロノーム・カウントイン）は `WorkState` から読む
- 書き出し（`render/`）は曲の中身と作業状態を受け取る。`tail_seconds`・`sample_rate`・`block_size` は `WorkState.render` から読む
- C++ への実行用データの形は変わらない

## 8. Desktop

- `npm run gen:types` で型を作り直す。`Track`・`MixBus`・`Arrangement`・`SessionSettings`・`MixdownSettings` から 2.2 の項目が消え、`CanonicalState.work` が増える
- `session/selectors.ts` に `selectTrackWork(state, trackId): TrackWork` と `selectBusWork(state, busId): BusWork` を足す。エントリがなければ Rust の既定値と同じ値を返す。既定値は `model/work.ts` に1か所で定義する
- 移動した項目を読んでいる画面（トラックの見出し、ミキサーのチャンネル、インスペクター、ルーラーのループ・パンチ・マーカー、トランスポート、録音、入力の選択）は、セレクターから読む。命令の送り方は変えない
- 復旧したときの通知（`RecoveryNotice`）は「Recovered project」「The latest version could not be read. Riffra opened the newest readable version.」を出す。操作は持たない
- `ScoreSyncNotice` に2つの状態を足す

| 状態          | 重要度    | 見出し                            | 本文                                                         | 操作                                                                                                |
| ------------- | --------- | --------------------------------- | ------------------------------------------------------------ | --------------------------------------------------------------------------------------------------- |
| `unreflected` | `warning` | `Project differs from score.yaml` | `Changes in the Project are not in the Score file.`          | `Restore score.yaml`（`history.head.origin === 'scoreFile'` のときだけ）、`Rebuild from score.yaml` |
| `held`        | `warning` | `score.yaml changed`              | `Rebuilding waits until the Project matches the Score file.` | `Rebuild from score.yaml`                                                                           |

`Restore score.yaml` は `project.restore-score`、`Rebuild from score.yaml` は今の `rebuildScore()` を呼ぶ。

## 9. モジュール構成

```text
crates/riffra-core/src/
├─ domain/
│  ├─ work.rs                 # 新規。WorkState、TrackWork、BusWork、RenderConditions
│  ├─ revision.rs             # 新規。RevisionNumber、Origin、CommitSource、RevisionMeta、HistoryIndex、定数
│  ├─ session/mod.rs          # 作業状態の項目を外す。score_owned_difference を 4.2 に
│  ├─ session/document.rs     # 版・作業状態・パッケージの文書（schema 4）
│  └─ arrangement/…           # 作業状態の項目と換算を外す
├─ application/history.rs     # History（索引、3.3・3.4 の規則、控え）
├─ app.rs                     # AppCore（3.2・3.6・4.4）
└─ ports/mod.rs               # ProjectStorage

crates/riffra-host/src/
├─ project_files.rs           # storage.rs を置き換える。ProjectFiles（5章）
├─ blob_store.rs              # plugin_state_store.rs を置き換える。VST の状態と Score の本文
├─ project.rs                 # パッケージの文書
└─ project_store.rs           # ProjectFiles を使う。要約は 5.7

crates/riffra-control/src/protocol.rs   # RequestOrigin
crates/riffra-runtime/src/
├─ api/table.rs, api/params, api/output # 7.3 の命令と出力
├─ host/open_project.rs       # ProjectCell::write(source)、ProjectWriter
├─ host/score_watch.rs        # 4.5
├─ host/project.rs            # commit_score、restore-score
├─ score_yaml/import.rs       # text による再構築、作業状態の引き継ぎを消す
├─ execution/, render/, runtime/transport* # 7.5
└─ render/history.rs          # 6.2
```

## 10. 消すもの

置き換えた後に使われなくなるものは、同じ変更で消す。互換のための分岐や別名を残さず、消した振る舞いを確かめていたテストも消す。

| 置き換えられるもの          | 主な対象                                                                                                                                                                                        |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| メモリの Undo 履歴          | 今の `History`、`AppCore::commit_accepted`・`history_sessions`                                                                                                                                  |
| `session.json` と保存の世代 | `SessionStore`、`SessionStorage`、`GENERATIONS_TO_KEEP`、`RecoveryCandidate`・`recovery_candidates`・`peek_recovery_metadata`、`saved_sessions`、`recovered_from_generation`                    |
| 世代の復元                  | `project.restore-generation` の命令と引数、`restore_generation`（host・runtime）、`Application::restore_project`、MCP の `project_restore`、Desktop の `RecoveryDialog` と `recoveryCandidates` |
| `plugin-state/`             | `PluginStateStore`（インラインの状態をそのまま読む分岐を含む）                                                                                                                                  |
| 旧い文書の読み替え          | `MixdownSettingsWire`、`MIN_SESSION_SCHEMA_VERSION`・`is_supported_schema_version`                                                                                                              |
| 作業状態の項目ごとの除外    | `score_performance_equals`・`score_track_equals`・`score_clip_equals`                                                                                                                           |
| 履歴の状態の取得            | `history.get`                                                                                                                                                                                   |

最後に、これらの名前で検索し、ほかに残っていないことを確かめる。

## 11. 不変条件

- `history.json` の `entries` は空でなく、`cursor < entries.len()`、`entries` の番号は昇順で重複しない
- `entries` と `score_base` が指す版のファイルと、それらが参照する blob は、常にディスクにある
- 作業状態の確定は版を積まない。曲の中身が変わらない確定は版を積まない
- Undo・Redo は版のファイルを書かない
- `WorkState.ppq` は、確定の後は常に今の版の PPQ と等しい
- Riffra がリンク先の score.yaml に書き込むのは `project.restore-score` だけである
- 未反映のあいだ、ファイル監視は再構築しない

## 12. テスト

テストは対象の実装と同じファイルに書く（Desktop は `src/test/` に置く）。

| 置き場所                 | 観点                                                                                                                                                                                                                                                |
| ------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `application/history.rs` | 3.3 の規則: Redo 側が外れる、上限で先頭が外れて `cursor` が合う、まとめの条件（4条件それぞれを1つずつ外すと、まとまらない）、`score_base` は外れても保持される、控えの範囲                                                                          |
| `app.rs`                 | 作業状態だけの確定は版を積まず sequence を進める／曲の中身が変わらない確定は何もしない／Undo・Redo・復元が `ensure_score_owned` を通らない／`commit_score` が `score_base` を進め、変化がなければ今の版を `score_base` にする／`unreflected` の判定 |
| `domain/work.rs`         | `rescale_to` の換算、`validate_and_normalize` の規則、曲にない ID のエントリを残し、トラックを消して Undo すると設定が戻る                                                                                                                          |
| `domain/session/mod.rs`  | `score_owned_difference` が録音の記録・`score_source`・ID と時刻を無視し、クリップのミュートを比べる                                                                                                                                                |
| `project_files.rs`       | 往復（積む → 閉じる → 開くと同じ索引・今の版・作業状態）／`history.json` が壊れたときの作り直し／今の版が壊れたときに古い版へ戻る／掃除で直線外の版と未参照の blob が消え、`score_base` の版は残る／版の文書の中の状態と本文が必ず参照になる        |
| `host/score_watch.rs`    | 4.5 の表の各行                                                                                                                                                                                                                                      |
| `host/project.rs`        | `project.restore-score`: 条件の各拒否、参照ファイルが変わっていると拒否、成功で本文が書かれ `score_base` が進み監視が再構築しない。Undo で Score の版を戻すと未反映になる                                                                           |
| `render/history.rs`      | 過去の版だけが参照する書き出しは消せ、今の版が参照する書き出しは消せない                                                                                                                                                                            |
| `riffra-control`         | `origin` のない要求を拒否する                                                                                                                                                                                                                       |
| Desktop `src/test/`      | セレクターの既定値、`ScoreSyncNotice` の2状態の表示と操作                                                                                                                                                                                           |

## 13. ドキュメント

この設計書は実装の計画であり、永続するドキュメントにはこの内容を写さない。`docs/` には仕組みの考え方と決まり、利用者と AI から見える振る舞いだけを、既存の文書の流れに合わせて書く。型・関数名・ファイルの形の書き写し、置き換える前の仕組みや経緯は書かない。

- `docs/architecture.md`: 状態の層の「曲の中身」と「作業状態」、版を積む確定、保存と復旧の章を新しい仕組みで書き直す
- `docs/data-model.md`: 曲の中身と作業状態の分け方、版と score base・未反映・保留の意味、score.yaml を戻す操作
- `docs/ipc.md`: 要求が送信元を持つこと
- `docs/mcp.md` と MCP の説明文: `history` ツールと `restore_score`
- `docs/ui-design.md` 8.2: 通知バーの Score の未反映・保留、復旧したセッション
- `agents/skills/riffra-headless/SKILL.md`: 7.3 の命令、リンク中の同期の状態と作り直しが履歴に残ること
- `docs/score-yaml.md` は Score YAML の言語仕様であり、CLI の `score spec` が章ごとに切り出して返す製品の一部である。Riffra の Project 側の振る舞い（版・同期・ID の決め方など）は書かない

## 14. 対象外

- リンク中に Score が持つ部分を画面から直すこと（[score-reflection.md](score-reflection.md)）
- 差分と履歴の画面（[revision-diff.md](revision-diff.md)）
- 履歴の分岐（木の形の履歴）
- 作業状態の Undo

## 15. 禁止事項

- 作業状態を版に入れること
- Undo・Redo で score.yaml に書き込むこと
- `score_base` の版を掃除で消すこと
- 版の文書を書いた後に書き換えること

## 16. コミットの分け方

各コミットでワークスペース全体のビルドとテストが通るようにする。保存の形式は2つ目のコミットで一度に新しい形式へ移し、途中の形式は作らない。

1. `feat(control): record the origin of control requests`（7.1、7.2）
2. `refactor: store projects as revisions with separate work state`（2章、3章、5章、6章、7.4、7.5、8章の型の読み替え、10章の該当部分）
3. `feat(runtime): commit score rebuilds as revisions`（4.1〜4.5、4.7）
4. `feat: add history list, restore, and score restore commands`（4.6、7.3、CLI、MCP、TS 型、10章の残り）
5. `feat(desktop): show score sync states and recovered projects`（8章の通知）
6. `docs: describe the revision history`（13章）
