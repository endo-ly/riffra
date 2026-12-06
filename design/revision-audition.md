# 版の聴き比べ

選んだ版を、確定せずに一時的に鳴らす（試聴）。再生しながら、変更前の版と今の版を切り替えて聴き比べられるようにする。

前提は [revision-history.md](revision-history.md) の版の履歴と作業状態、[revision-diff.md](revision-diff.md) の差分と範囲である。全体像は [collaborative-editing.md](collaborative-editing.md) を参照する。

## 1. 目的と範囲

| 項目   | 内容                                                                                                                             |
| ------ | -------------------------------------------------------------------------------------------------------------------------------- |
| 目的   | AI や自分の変更を、変更前と同じ範囲・同じ聴き方で切り替えて聴き、残すか戻すかを決められるようにする                              |
| 範囲   | 試聴の決まりと終わり方、方式の選び方（そのまま鳴らす／書き出して鳴らす）、投影の仕組みへの試聴の追加、命令と通知、Desktop の操作 |
| 範囲外 | 3つ以上の版の比較、試聴の録音、試聴中の編集                                                                                      |

## 2. 試聴の決まり

| 決まり     | 内容                                                                                                      |
| ---------- | --------------------------------------------------------------------------------------------------------- |
| 鳴らすもの | 選んだ版の曲の中身と、**今の**作業状態（ミュート・ソロ・ループ範囲）。作業状態は版の PPQ に換算して重ねる |
| 確定しない | 試聴は正準状態・履歴・保存に触れない。sequence も進めない                                                 |
| 一度に1つ  | 試聴は Host に1つだけ。新しく始めると前の試聴は終わる                                                     |
| 範囲       | 試聴は範囲（差分のまとまりの範囲）を持つ。始めるとき、ループ範囲をその範囲にしてループを有効にする        |
| 比べる相手 | 今の版。試聴を終えると今の版の音に戻る。「変更前 ⇄ 今」の切り替えは、試聴の開始と終了の繰り返しである     |

### 2.1 試聴が終わるとき

| きっかけ                                                                     | 動作                                                                                                                                              |
| ---------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| `audition.stop`                                                              | 今の版の投影に戻す                                                                                                                                |
| 版を積む確定、Undo・Redo                                                     | 確定の投影を出した後に試聴を終える。確定の投影は 4.2 のとおり canonical の意図の更新だけになるため、試聴を終えたときに新しい版が1回だけ投影される |
| Project の切り替え、録音の開始、ランタイムの再起動、プラグインを読み込む編集 | 試聴を終える                                                                                                                                      |
| 書き出しの方式で準備中の `audition.stop`                                     | 書き出しのジョブを取り消す                                                                                                                        |

作業状態だけの確定（ミュートやループ範囲の変更）では試聴を続け、試聴の投影を新しい作業状態で作り直す。作り直しのあいだも前の試聴の graph が鳴り続け、今の版の音は挟まらない。

プラグインを読み込む編集（VST3 の音源の設定、エフェクトの追加、欠けたプラグインの置き換え）は、候補の graph を試聴の代わりに準備するので、Host がその命令の処理の初めに試聴を終える。候補が拒否されても、試聴の表示だけが残ることはない。

別の試聴が鳴っているときに書き出しの方式で試聴を始めるときは、前の試聴を終えてから書き出しを始める。準備のあいだは今の版が鳴る。

## 3. 方式の選び方

| 方式                   | 条件                                              | 鳴らし方                                                                               |
| ---------------------- | ------------------------------------------------- | -------------------------------------------------------------------------------------- |
| そのまま（`live`）     | 選んだ版と今の版で、VST3 のデバイスの集まりが同じ | 選んだ版から実行用データを作り、試聴として投影する。C++ は音源のインスタンスを使い回す |
| 書き出し（`rendered`） | それ以外                                          | 選んだ版の範囲をオフラインで書き出し、その音声だけを鳴らす投影を作る                   |

「VST3 のデバイスの集まりが同じ」は、トラック・バス・マスターの各デバイス（音源とエフェクト）のうち VST3 のものについて、`(持ち主, デバイス ID)` から `Vst3Plugin` の値（パス・状態・パラメーター・バイパス）への対応が、2つの版で完全に一致することをいう。内蔵音源の違いは、読み込みが軽いので条件に入れない。

重い音源を2つ同時に読み込まず、切り替えのたびに読み込み直しもしないための区別である。

## 4. そのまま鳴らす方式

### 4.1 投影

1. 選んだ版の曲の中身を `AppCore::revision` で得る
2. 今の作業状態を複製し、`rescale_to(選んだ版の PPQ)` する
3. `execution::project_session(data_root, catalog, project_id, &版, &作業状態)` で実行用データを作る
4. 4.2 の試聴として投影する

### 4.2 投影の仕組みへの追加

`runtime/projection_machine.rs` に試聴を足す。投影の仕組みは、canonical の意図と試聴の意図を別に持つ。**目標の graph** は、試聴の意図があれば試聴、なければ canonical である。

```rust
struct Machine {
    canonical: Option<CanonicalIntent>,
    /// Graph of the running audition. While it is set, it is the projection
    /// target and canonical submissions only update the canonical intent.
    audition: Option<Arc<ProjectedTimeline>>,
    // ...
}
```

- `Graph` の `Origin` に `Audition` を足す。試聴の graph の key は、常に canonical の意図の key にそろえる（準備中に canonical の key が進んでも、確定時と `RestoreCanonical` で合わせる）
- 入力ごとの動作

| 入力                             | 動作                                                                                                                                                                                               |
| -------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `SubmitAudition { projection }`  | canonical の意図がなければ拒否する。試聴の意図を `projection` にし、準備と確定を行う。キューにある要求（canonical を含む）は置き換え、準備中の canonical の job は目標でなくなるので準備後に捨てる |
| `SubmitCanonical`                | canonical の意図を更新する。試聴の意図があるときは**投影しない**。現役の試聴の graph の key を新しい key にそろえ、待ち手には今の状態を返し、結果は `Adopted` とする                               |
| `EndAudition`                    | 試聴の意図があれば消し、試聴の準備中の job とキューを取り消して、canonical の意図を投影する（現役の graph が canonical の意図と同じなら採用する）。試聴の意図がなければ何もしない                  |
| ランタイムの世代や音声環境の変化 | 試聴の意図も消す                                                                                                                                                                                   |

- 判定はすべて目標の graph について行う
  - job が有効か: 試聴の job は試聴の意図と同じ graph のとき、canonical と候補の job は試聴の意図がないときだけ、今までの規則で有効
  - `ready_for(key)`: job もキューもなく、現役の graph が目標（試聴の意図があれば試聴の graph、なければ試聴でない graph）で、その key が `key`
  - `pending_for(key)`: 目標の graph を準備中かキューに持ち、その key（試聴なら canonical の意図の key）が `key`
  - 状態の `Queued`・`Preparing`: 目標の graph の要求がキューにあるか準備中のとき
- `origin = Audition` の graph は、内容が同じでも canonical の graph として採用しない
- `RuntimeProjectionStatus` に `audition: bool`（現役の graph が試聴か）を足す

この規則で、試聴中の再生の開始は試聴の graph で始まり、作業状態の確定で今の版が挟まることもない。

`ProjectionCoordinator` と `RuntimeReconciler` に、`submit_audition(projection) -> Result<RuntimeProjectionStatus, RuntimeError>`（準備の完了まで待つ）と `end_audition()` を足す。

Host の確定（`publish_commit`）は、次の順に行う。

1. canonical の投影を出す（試聴中なら意図の更新だけになる）
2. 版が動いていれば試聴を終える（`EndAudition` が新しい版を投影する）
3. 試聴が続いていれば、新しい作業状態で試聴を作り直す

## 5. 書き出して鳴らす方式

### 5.1 書き出し

- 書き出す範囲は、試聴の範囲の始点から、終点に作業状態の `render.tail_seconds` を足した位置まで
- 鳴らす内容は、選んだ版の曲の中身と、今の作業状態（ミュート・ソロを含む）。マスターのエフェクトとマスタリングも含める
- 今の書き出しの仕組み（`build_render_plan` と `RenderWorker::render_timeline_offline_cancellable`）を使う。ただし、書き出しの履歴（`renders/`）にも素材にも登録しない。`render/audition.rs` に `render_audition(worker, context, range, output: &Path, cancelled)` を足し、書き出し先のファイルだけを作る
- 書き出し先は `<data_root>/cache/audition/<project-id>/<revision>-<start_tick>-<end_tick>-<work_hash>.wav`。`work_hash` は、焼き込まれる作業状態（下の表）の JSON の SHA-256 の先頭16文字。同じ名前のファイルがあれば、ジョブを始めずにそのまま 5.2 の投影をして `Rendered` にする

作業状態の項目は、書き出して鳴らす方式で次のように扱う。

| 区分               | 項目                                                         | 使い方                 |
| ------------------ | ------------------------------------------------------------ | ---------------------- |
| 書き出しに焼き込む | トラック・バスのミュートとソロ、`render`                     | 書き出しと `work_hash` |
| 鳴らすときにかける | ループ範囲、パンチ、メトロノーム、カウントイン               | 5.2 の投影             |
| 音に関係しない     | マーカー、メモ、トラックの色・録音待機・モニター・入力の経路 | 使わない               |

- `work_hash` は、焼き込む以外の項目を既定値に戻し、既定値のトラックとバスの項目を取り除いた作業状態から作る（`render/audition.rs` の `baked_work`）。残す項目ではなく戻す項目を挙げるのは、`WorkState` に項目が増えたとき、戻し忘れは書き出し直しが増えるだけで済み、古い音を鳴らすことにならないためである。オフラインの書き出しはメトロノームとループを鳴らさない
- 書き出しはジョブ（`JobKind::Audition`）として行い、進み具合を通知する

### 5.2 投影

書き出した音声だけを鳴らす曲の中身を、その場で作る。

- 音声トラック1本（ID `audition:track`）に、音声クリップ1つ（ID `audition:clip`、素材 ID `audition:<ファイル名>`）を、範囲の始点に置く
- トラックとマスターの音量は 0 dB、パンは中央、エフェクトなし、バスなし。テンポと拍子は選んだ版のもの
- 作業状態は、今のもの（選んだ版の PPQ に換算したもの）からトラックとバスの項目を除いて使う。ミュート・ソロは書き出しに反映済みであり、ループ範囲やメトロノームは今の作業状態のとおりに鳴らす
- `ResolvedResources.audio_paths` に、素材 ID からキャッシュのファイルへの対応を直接入れる。素材の登録（SQLite）はしない。`execution/resolve.rs` に、この対応を足して投影する `project_audition_audio(...)` を足す

### 5.3 キャッシュ

- Project ごとに最大8ファイル。超えたら古いものから消す
- Project を閉じたとき、その Project のキャッシュを消す。Host の起動時に `cache/audition/` を空にする

## 6. 命令と通知

```text
AuditionStart = "audition.start" (AuditionStartParams) -> AuditionStatus, project;
AuditionStop = "audition.stop" (EmptyParams) -> AuditionStatus, project;
```

```rust
pub struct AuditionStartParams {
    pub revision: RevisionRef,
    /// Range in the head revision's ticks.
    pub range: TickRange,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AuditionStatus {
    pub state: AuditionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub revision: Option<RevisionNumber>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub range: Option<TickRange>,
    /// Background job while a rendered audition is prepared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub job_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum AuditionState {
    #[default]
    Idle,
    Preparing,
    Live,
    Rendered,
}
```

- `audition.start` の手順: 録音中なら拒否する。範囲を選んだ版の PPQ に換算する。ループ範囲をその範囲にしてループを有効にする（作業状態の確定）。3章で方式を選ぶ。`live` は準備の完了を待って `Live` を返す。`rendered` はキャッシュがあればそのまま投影して `Rendered` を返し、なければジョブを始めて `Preparing` を返し、書き出しが終わったら投影して `Rendered` にする
- 今の版を指した `audition.start` は、試聴を終えて `Idle` を返す
- 状態が変わるたびに `HostEvent::AuditionStatusChanged(AuditionStatus)` を通知する
- Safe Mode では `audition.start` を拒否する（再生系の命令と同じ）
- 再生中なら、再生位置を保ったまま投影を切り替える。切り替えのあいだ音が途切れるのは許す
- CLI は `riffra audition start --revision <ref> --start <position> --end <position>` と `riffra audition stop` を持つ（位置は今の `MusicalPosition` の書き方）。MCP には足さない

## 7. Score から作るトラックとデバイスの ID

`live` が使えるかは、2つの版でデバイスの ID が一致するかで決まる。Score から新しく作るトラックとデバイスの ID を、乱数ではなく楽器 ID から決まる値にする。

| 対象             | ID                                                                                                                |
| ---------------- | ----------------------------------------------------------------------------------------------------------------- |
| 楽器のトラック   | `score:track:<楽器 ID>`。同じ楽器の2本目以降は、レーンのゲインの昇順で `score:track:<楽器 ID>:<n>`（n は 2 から） |
| キットのトラック | `score:track:<キット ID>`                                                                                         |
| 音源             | `score:device:<楽器 ID またはキット ID>:source`                                                                   |
| エフェクト       | `score:device:<持ち主の ID>:effect:<エフェクトの id>`                                                             |

- 前の版から対応が付いたトラックとデバイスは、今と同じく前の ID を保つ。この規則は、新しく作るときだけに使う
- `score_yaml/import.rs` で `Uuid` を振っている箇所（`score:track:<uuid>`、`score:device:<uuid>`）を置き換える。それで `import.rs` の `Uuid` の使い道がなくなれば、その import も消す
- この規則で、トラックを消して作り直した版どうしでも ID がそろい、試聴で音源が読み込み直されない

## 8. Desktop

### 8.1 操作

[revision-diff.md](revision-diff.md) 6.1 の変更の一覧の各行に、`Listen` と並べて `Compare` を足す。

1. `Compare` を押すと、`Listen` と同じくループ範囲を設定して再生し、履歴の画面の上部に切り替えのボタンを出す
2. 切り替えのボタンは `Before (#44)` と `Now` の2つ。`Before` は差分の `from` の版（`Not in score.yaml` の行なら score base）、`Now` は今の版
3. `Before` を押すと `audition.start`（`revision` は `from`、`range` はその行の範囲）、`Now` を押すと `audition.stop`
4. `Preparing` のあいだは `Before` のボタンに進み具合を出し、押せなくする

### 8.2 状態の表示

- 試聴中（`Live`・`Rendered`）は、通知バーに `Playing version #44` を出し、操作 `Back to current`（`audition.stop`）を置く。`docs/ui-design.md` 8.2 の「作業と並行して続く状態」にあたる
- 試聴中もタイムラインは今の版を表示する。聴いている版は通知バーと切り替えのボタンで示す
- `session/slices/history.ts` に `audition: AuditionStatus` を足し、`AuditionStatusChanged` で更新する

## 9. モジュール構成

```text
crates/riffra-runtime/src/
├─ host/audition.rs                                # 新規。試聴の状態、方式の選び方、終わり方、命令の処理
├─ runtime/projection_machine.rs                   # 4.2
├─ runtime/projection_coordinator.rs, runtime.rs   # submit_audition、end_audition
├─ render/audition.rs                              # 新規。5.1
├─ execution/resolve.rs                            # 5.2 の素材の対応
├─ score_yaml/import.rs                            # 7章
└─ api/…                                           # 6章の型と命令
apps/cli/src/args.rs                               # audition start / stop
apps/desktop/src/features/history/                 # Compare と切り替えのボタン
apps/desktop/src/app/status/                       # 通知バーの試聴中の行
```

## 10. 不変条件

- 試聴は、ループ範囲の設定のほか、正準状態・履歴・作業状態・保存に触れない
- 試聴中の canonical の投影は意図の更新だけであり、試聴の graph を置き換えない。版を積む確定では、その意図が記録された後に試聴が終わり、新しい版が1回だけ投影される。試聴の graph が canonical と取り違えられることはない
- 試聴中の作業状態の確定と再生の開始で、今の版の音が挟まらない
- `live` の試聴で、VST3 の音源やエフェクトが新たに読み込まれることはない
- 試聴の書き出しは、書き出しの履歴と素材の登録に現れない

## 11. テスト

| 置き場所                        | 観点                                                                                                                                                                                                                      |
| ------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `runtime/projection_machine.rs` | 試聴中の canonical の submit は意図だけを更新し、試聴の graph が新しい key で準備済みのまま残る。試聴の終了で最新の canonical の意図が投影され、試聴の準備が取り消される。試聴が準備中・キューの canonical の要求に代わる |
| `host/audition.rs`              | 方式の選び方（VST3 の状態だけが違えば `rendered`、内蔵音源だけが違えば `live`）。2.1 の終わり方の各行。作業状態だけの確定では試聴が続く                                                                                   |
| `render/audition.rs`            | 書き出しが履歴に登録されない。キャッシュの名前が焼き込まれる作業状態だけで変わる                                                                                                                                          |
| `score_yaml/import.rs`          | 新しく作るトラックとデバイスの ID が 7章の規則になり、前の版から対応したものは前の ID を保つ                                                                                                                              |
| Desktop `src/test/`             | `Compare` と切り替えのボタン、`Preparing` の表示、通知バーの `Back to current`                                                                                                                                            |

## 12. ドキュメント

永続するドキュメントには、この設計書の型や手順を写さず、仕組みの考え方と使う人に見える振る舞いだけを書く。

- `docs/audio-engine.md`: 投影に試聴があり、canonical とどう関わり、いつ終わるか
- `docs/ui-design.md`: 履歴の画面の `Compare`、通知バーの試聴中の行
- `docs/data-model.md`: Score から作るトラックとデバイスの ID が楽器 ID から決まること
- `agents/skills/riffra-headless/SKILL.md`: `audition`
- `docs/score-yaml.md` は Score YAML の言語仕様であり、CLI の `score spec` が章ごとに切り出して返す製品の一部である。Riffra の Project 側の振る舞い（版・同期・ID の決め方など）は書かない

## 13. 対象外

- 3つ以上の版の切り替え
- 試聴中の編集（版を積む編集をすると試聴は終わる）
- 書き出しの方式での、範囲を超えた再生（範囲の外は無音になる）

## 14. 禁止事項

- 試聴のために版を積むこと
- 試聴の書き出しを、書き出しの履歴や素材として登録すること
- 試聴の graph を canonical として扱うこと

## 15. コミットの分け方

1. `feat(runtime): derive score track and device ids from instruments`（7章）
2. `feat(runtime): add auditions to the projection machine`（4.2）
3. `feat(runtime): audition revisions live or rendered`（2章、3章、4.1、5章、6章、CLI、TS 型）
4. `feat(desktop): compare revisions`（8章）
5. `docs: describe revision auditions`（12章）
