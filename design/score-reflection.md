# 画面の変更を score.yaml に取り込む

Score にリンクした Project でも、人が画面から曲を直せるようにする。直した内容は未反映として示し、AI が score.yaml の抽象（パターン・出現・度数）に畳んで書き戻す。書き戻しの作り直しは、取り込めずに残った差分を返す。

前提は [revision-history.md](revision-history.md) の版の履歴と score base、[revision-diff.md](revision-diff.md) の差分である。全体像は [collaborative-editing.md](collaborative-editing.md) を参照する。

## 1. 目的と範囲

| 項目   | 内容                                                                                                                                      |
| ------ | ----------------------------------------------------------------------------------------------------------------------------------------- |
| 目的   | 人の画面操作 → score.yaml → AI の往復を成り立たせる                                                                                       |
| 範囲   | リンク中の編集の受け付け、AI に渡す差分、AI が書けない素材の書き出し、取り込みの作り直しと残った差分、Desktop の未反映の表示、AI への手順 |
| 範囲外 | score.yaml の文字列を Riffra が規則で書き換えること。書き換えるのは AI である                                                             |

## 2. リンク中の編集の受け付け

- `riffra-core/src/app.rs` の `ensure_score_owned` を、呼び出しとエラーの文言ごと消す。リンク中の Project でも、すべての編集を受け付ける。Undo・Redo・復元をこの確認から外していた分岐も、確認がなくなるので消す
- 編集で Score が持つ部分が変わると、[revision-history.md](revision-history.md) 4.3 のとおり未反映になる。ファイル監視は 4.5 のとおり再構築を止める
- VST の画面で変えた状態も同じく受け付ける。続く保存は `plugin.state` の1つの版にまとまる
- リンク中の編集の拒否を確かめていたテスト（`linked_score_projects_reject_score_owned_edits_and_keep_work_state`）は消し、受け付けて未反映になることを確かめるテストを足す

## 3. 取り込みの流れ

```mermaid
sequenceDiagram
    participant P as 人（Desktop）
    participant H as Host
    participant A as AI
    participant Y as score.yaml
    P->>H: 画面で編集（版 #44, #45）
    H-->>P: 未反映（score base = #43）
    A->>H: history.diff from=scoreBase to=head
    H-->>A: 変化と Score 上の位置
    A->>H: project.score.write-plugin-state / write-audio（必要なとき）
    H-->>A: 曲フォルダ内のパス
    A->>Y: score.yaml を書き換える
    A->>H: project.rebuild-score
    H->>H: 作り直して版 #46（ScoreFile）、score base = #46
    H-->>A: 残った差分（#45 → #46）
```

1. AI は `history.diff`（`from = "scoreBase"`、`to = "head"`）で未反映の変化を得る。消した・変えた音符には、元になった Score 上の位置（`location`）と共有の数（`uses`）が付く
2. VST の状態や録音の音声を Score に入れる必要があれば、4章の命令で曲フォルダに書き出す
3. AI は score.yaml を書き換える。パターン全体に効かせるか、その出現だけにするか（`from` / `replace` で分ける）は、AI が `uses` と人の意図から判断する
4. AI は `project.rebuild-score` を呼ぶ。未反映のあいだはファイル監視が再構築しないので、取り込みは常にこの明示の呼び出しで行う
5. Host は作り直して版を積み、score base を進める（[revision-history.md](revision-history.md) 4.4）。結果に残った差分（5章）が入る
6. AI は残った差分を確かめる。意図どおりでなければ、score.yaml を直して 4 からやり直すか、人に伝える。人が直した状態は履歴に残っているので、Undo で戻せる

## 4. 素材の書き出し

AI は、VST の状態や録音の音声を自分で書けない。Host が曲フォルダへ書き出し、score.yaml に書く値を返す。

### 4.1 命令

```text
ProjectScoreWritePluginState = "project.score.write-plugin-state" (ScoreWritePluginStateParams) -> ScoreFileWritten, project;
ProjectScoreWriteAudio = "project.score.write-audio" (ScoreWriteAudioParams) -> ScoreAudioWritten, project;
```

```rust
pub struct ScoreWritePluginStateParams {
    pub owner: DeviceOwner,
    pub device_id: String,
    /// Path relative to the song folder, such as `states/bass.json`.
    pub path: String,
}

pub struct ScoreWriteAudioParams {
    pub clip_id: String,
    /// Path relative to the song folder, such as `audio/take-03.wav`.
    pub path: String,
}

pub struct ScoreFileWritten {
    /// The path to write in the Score, relative to the song folder.
    pub path: String,
}

pub struct ScoreAudioWritten {
    pub path: String,
    /// Placement of the clip in the Score form; absent outside the form.
    pub at: Option<ScorePosition>,
    pub offset_seconds: f64,
    pub duration_seconds: f64,
    pub gain_db: f64,
    pub fade_in_seconds: f64,
    pub fade_out_seconds: f64,
}
```

`DeviceOwner` と `ScorePosition` は [revision-diff.md](revision-diff.md) の型を使う。

### 4.2 規則

| 規則       | 内容                                                                                                                                                                                                                                                                                 |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 曲フォルダ | 今の版の `score_source.path` の親フォルダ。リンクしていなければ `scoreUnlinked` で拒否する                                                                                                                                                                                           |
| パス       | 相対パスで、正規化した結果が曲フォルダの中に収まること。`..` や絶対パスは `invalidScorePath` で拒否する。拡張子は、状態は `.json`、音声は `.wav`                                                                                                                                     |
| 上書き     | 許す。原子置換で書く。同じ状態を直して書き直す場面があるためである                                                                                                                                                                                                                   |
| 状態の形式 | `score_yaml/export/production.rs` の `state_file` が書く形式と同じ。この関数から、ファイルを書く部分を `write_plugin_state_file(plugin, entry, path)` として切り出し、書き出しと共有する。カタログに安定した識別子がないプラグインは `pluginIdentifierMissing` で拒否する            |
| 音声       | クリップの素材のファイルを丸ごとコピーする。`offset_seconds` と `duration_seconds` は、クリップの `source_range` と `timeline_duration` を素材のサンプルレートで秒にしたもの。`at` は、クリップの開始を [revision-diff.md](revision-diff.md) 4.2 と同じ方法で Score の位置にしたもの |
| 版         | どちらの命令も Project を変えない。版を積まない                                                                                                                                                                                                                                      |

曲フォルダとパスの検証は `score_yaml/song_folder.rs` に置く。

## 5. 残った差分

`project.rebuild-score` の出力 `ScoreRebuild` に、残った差分を足す。

```rust
pub struct ScoreRebuild {
    // 今の項目はそのまま
    /// Changes between the unreflected head and the rebuilt revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub residual: Option<HistoryDiff>,
}
```

- 作り直しの前に未反映だった（`HistoryState.unreflected == true`）ときだけ付ける
- 中身は、作り直しの前の今の版を `from`、作り直した版を `to` とした `history.diff` と同じ（[revision-diff.md](revision-diff.md) 5章）。`from` は Score から作られた版ではないので、`ScorePosition` は付き、`ScoreLocation` は付かない
- 作り直しで版が積まれなかった（Score の結果が今の版と同じ）ときは、変化のない差分になる

残った差分に含まれやすいもの:

| 変化                                             | 理由                                                                                             |
| ------------------------------------------------ | ------------------------------------------------------------------------------------------------ |
| パターン全体に効かせたため、ほかの出現も変わった | AI が共有のまま直した。意図どおりなら問題ない                                                    |
| クリップのミュートなど、Score で書けない項目     | Score YAML の書き出しで省略になるものと同じ（[score-yaml-export.md](score-yaml-export.md) 3.12） |

画面で作ったトラックは、取り込むと Score から作ったトラック（別の ID）になる。差分はトラックを名前と種類で対応させる（[revision-diff.md](revision-diff.md) 3.2）ので、ID の違いだけでは残った差分に出ない。

## 6. Desktop

### 6.1 未反映の通知

[revision-history.md](revision-history.md) 8章の `ScoreSyncNotice` の2つの状態を、次に置き換える。

| 状態          | 重要度    | 見出し                      | 本文                                                           | 操作                                                                                               |
| ------------- | --------- | --------------------------- | -------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| `unreflected` | `info`    | `Changes not in score.yaml` | `Ask your agent to bring these changes into the Score.`        | `Show changes`、`Restore score.yaml`（今の版が `scoreFile` のときだけ）、`Rebuild from score.yaml` |
| `held`        | `warning` | `score.yaml changed`        | `Rebuilding waits until the Project changes are in the Score.` | `Show changes`、`Rebuild from score.yaml`                                                          |

- 画面の編集で未反映になるのは普通の作業の流れなので、`unreflected` の重要度は `info` にする
- `Show changes` は `History` タブを開き、6.2 の行を選ぶ
- `Rebuild from score.yaml` は画面の変更を捨てる操作なので、確認のダイアログ（`Discard changes not in score.yaml?`、本文 `They stay in the history and can be restored.`）を出す

### 6.2 履歴の画面

未反映のあいだ、`History` タブの版の一覧の先頭に `Not in score.yaml` の行を出す。選ぶと、`from = scoreBase`、`to = head` の差分を変更の一覧に出す。色付けと `Listen` は [revision-diff.md](revision-diff.md) 6.2・6.3 と同じ。

## 7. AI への手順

`agents/skills/composition/references/score-workflow.md` と `agents/skills/riffra-headless/SKILL.md` に、次の手順を書く。

1. Score の同期の状態が `unreflected` か `held` なら、人の変更がある。先に取り込む
2. `history diff --from score-base --to head` で変化を読む
3. 音符の変化は `location` の Score の位置を直す。`uses` が2以上なら共有されたパターンであり、変化が1つの出現だけにあるなら、その出現だけを分ける。判断できなければ人に聞く
4. 状態や音声の変化は `project.score.write-plugin-state` / `project.score.write-audio` で書き出し、返ったパスと値を score.yaml に書く
5. `project rebuild-score` を呼び、`residual` を読む。意図しない変化が残っていれば直す。Score で書けないものは人に伝える
6. `held` のときに score.yaml を書き換えた場合も、5 で取り込む

## 8. モジュール構成

```text
crates/riffra-core/src/app.rs                             # ensure_score_owned を消す
crates/riffra-runtime/src/host/project.rs                 # rebuild の残った差分、素材の書き出し
crates/riffra-runtime/src/score_yaml/export/production.rs # write_plugin_state_file の切り出し
crates/riffra-runtime/src/score_yaml/song_folder.rs       # 新規。曲フォルダとパスの検証
crates/riffra-runtime/src/api/…                           # 4.1、5章の型
apps/cli/src/args.rs                                      # project score write-plugin-state / write-audio
apps/cli/src/mcp/tools.rs                                   # project ツールの write_score_plugin_state / write_score_audio
apps/desktop/src/features/project/ScoreSyncNotice.tsx
apps/desktop/src/features/history/                        # Not in score.yaml の行
```

## 9. 不変条件

- リンク中の Project で、編集が Score を理由に拒否されることはない
- 未反映のあいだ、Riffra は score.yaml を書かず（`project.restore-score` を除く）、自動で作り直さない
- 取り込みの作り直しの後、score base は今の版である
- 素材の書き出しは曲フォルダの外に書かない

## 10. テスト

| 置き場所                    | 観点                                                                                                                                                                                                        |
| --------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `app.rs`                    | リンク中の Project で Score が持つ部分の編集が受け付けられ、未反映になる                                                                                                                                    |
| `host/project.rs`           | 画面で音符を直す → score.yaml を直して `rebuild-score` → score base が進み、`residual` が空。共有された旋律を全部の出現で直すと、`residual` にほかの出現の変化が出る。未反映でなければ `residual` は `None` |
| `score_yaml/song_folder.rs` | パスの検証（`..`、絶対パス、拡張子、曲フォルダの外）                                                                                                                                                        |
| `host/project.rs`           | `write-plugin-state` で書いた状態を score.yaml の `state` に書いて作り直すと、元と同じ状態になる。`write-audio` の `at` と秒の値                                                                            |
| Desktop `src/test/`         | 通知の2状態と操作、`Rebuild from score.yaml` の確認、`Not in score.yaml` の行                                                                                                                               |

## 11. ドキュメント

永続するドキュメントには、この設計書の型や手順を写さず、使う人に必要なことだけを書く。

- `docs/data-model.md`: リンク中も画面で編集できること、未反映と保留、取り込みの考え方
- `docs/score-yaml-workflow-plan.md`: 「GUI で直した内容を YAML に戻す」の仮決定と、それを作る作業の節を、この仕組みに合わせて書き直す
- `docs/mcp.md`、`agents/skills/riffra-headless/SKILL.md`: 4.1 の命令（素材の書き出し）と `residual` の使いどころ
- 7章の手順はスキルに書く
- `docs/score-yaml.md` は Score YAML の言語仕様であり、CLI の `score spec` が章ごとに切り出して返す製品の一部である。Riffra の Project 側の振る舞い（版・同期・ID の決め方など）は書かない

## 12. 対象外

- Riffra が score.yaml の文字列を規則で書き換えること
- 人が画面で「全部の出現か、この出現だけか」を選ぶこと（AI が判断する）
- Score で書けない項目を Score の仕様に足すこと

## 13. 禁止事項

- 未反映のあいだに、Riffra が score.yaml を書くこと（`project.restore-score` を除く）
- 素材の書き出しで、曲フォルダの外に書くこと
- 残った差分を返さずに、人の変更を捨てる作り直しをすること

## 14. コミットの分け方

1. `feat(core): accept score-owned edits in linked projects`（2章）
2. `feat(runtime): write plugin states and audio into the song folder`（4章）
3. `feat(runtime): report residual changes after a score rebuild`（5章）
4. `feat: add score file commands to the CLI and MCP`（4.1 の入口、TS 型）
5. `feat(desktop): show changes not in score.yaml`（6章）
6. `docs: describe bringing GUI edits into the score`（7章、11章）
