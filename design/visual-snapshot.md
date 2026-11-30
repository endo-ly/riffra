# VisualSnapshot の生成と書き出し

Project の正準状態から、時刻同期された可視化データ `VisualSnapshot` を作り、JSON ファイルとして書き出す。
ピアノロール・コード進行・五度圏・リズムレーンの描画と、HyperFrames による動画化は、すべてこのデータだけを読む。全体構想は [showcase-ui.md](showcase-ui.md) を参照。

## 1. 目的と範囲

| 項目           | 内容                                                                                                                                 |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| 目的           | 描画側が Project・Score・テンポ計算を知らずに済むよう、時刻を秒へ展開し、和声とトラックの意味づけまで済ませたデータを出す            |
| 対象           | Active Project の正準状態。Score にリンクしている場合は、正準状態に無い主音・スケールとドラムの判定材料を、リンク済み Score から補う |
| 保証すること   | 同じ正準状態（と同じリンク済み Score）からは、常にバイト単位で同じ JSON が出る。描画に渡す音は、実際に鳴る音（§4.4）                 |
| 保証しないこと | 音声クリップの可視化、トラック分類の手動上書き、歌詞のフレーズ分割                                                                   |
| 前提の修正     | Score 取り込みで作る和声の音名を、主音と度数どおりに綴る（§5）                                                                       |

音源（VST3・内蔵音源）ごとの事情は判定に持ち込まない。音源名・プリセット名・ライブラリのカテゴリ名・特定の音源の鍵盤割り当て（GM ドラムマップなど）は使わず、Score と正準状態に構造として書かれた事実だけから決める。

## 2. 入口

### 2.1 命令

`music.export-midi` と同じく、Project を変えずにファイルを書く `project` 群の命令とする。可視化データ `visual.json` と、それを描くレンダラーを新しいフォルダへ書く。

`api/table.rs` の `ProjectExportScore` の次の行:

```text
ProjectExportVisual = "project.export-visual" (ProjectExportVisualParams) -> VisualExport, project;
```

`api/params/project.rs`（`ProjectExportParams` の次）:

```rust
/// Writes the active Project's visual snapshot and the renderer that draws it.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectExportVisualParams {
    /// Folder to create; it must not exist.
    pub path: PathBuf,
}
```

`api/output/project.rs`（`MidiExport` の次）と、`ControlOutput` の `VisualExport(VisualExport)`:

```rust
/// Result of exporting a visual snapshot and its renderer.
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualExport {
    /// Folder the visual export was written to.
    pub path: String,
}
```

| 箇所                                        | 内容                                                                                                                                                                                                                                                                 |
| ------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `api/client.rs`                             | `ProjectCommand::ProjectExportVisual(params) => resolve_path(&mut params.path)?`                                                                                                                                                                                     |
| `dispatcher/project.rs` / `host/project.rs` | `crate::visual::export(&session, &showcase_resources_root, &params)` を呼ぶ。`showcase_resources_root` は Host と standalone の Dispatcher が持つ Showcase 同梱リソースの場所                                                                                        |
| `crate::visual::export`                     | `Result<VisualExport, String>`。フォルダが存在する（`visual export folder already exists: {path}`）、クリップが無い、リソースが無い（`showcase resources are missing: {path}`）ときは、何も作らずに拒否する。書き込み失敗は `could not write visual export: {error}` |
| 書き込み                                    | `path` を作り、`serde_json::to_vec_pretty` の結果を `visual.json` に書き、Showcase 同梱リソースのファイルをそのままコピーする。`master.wav` はこの命令では書かない                                                                                                   |
| TypeScript                                  | `npm run gen:types` で `VisualExport` と `ControlOutput` を再生成する                                                                                                                                                                                                |

書き出すフォルダの構成:

```text
<path>/
├── visual.json
├── visual-renderer.js
└── OFL-*.txt
```

完成 WAV は `render start --output-path <path>/master.wav` で同じフォルダへ書き出せる。

### 2.2 CLI・MCP・スキル

```bash
riffra --attach project export-visual ./my-song-visual
riffra --attach render start --output-path ./my-song-visual/master.wav --wait
```

| 箇所                                     | 内容                                                                                                                                                                                                                                                                        |
| ---------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/cli/src/args.rs`                   | `ProjectCommand::ExportVisual(ProjectExportVisualArgs)`。引数は位置引数 `path: PathBuf`（`Folder to create; it must not exist.`）                                                                                                                                           |
| `apps/mcp/src/tools.rs`                  | `project` ツールの `action("export_visual", "project.export-visual")`。説明文は `export_visual writes the active Project's visual snapshot and the renderer that draws it into a new folder; render the master audio into the same folder with render start and outputPath` |
| `agents/skills/riffra-headless/SKILL.md` | `project export-score` の行の次に `project export-visual <path>` の行がある                                                                                                                                                                                                 |

## 3. データ契約

時刻はすべて曲頭からの秒（`f64`）で、`ProjectTimebase::ticks_to_seconds` で求める。Rust の型は `crate::visual` に置き、`Serialize` のみを derive する。直列化は `rename_all = "camelCase"`、省略可能値は `skip_serializing_if = "Option::is_none"`。

```ts
interface VisualSnapshot {
  schemaVersion: 1;
  title: string;
  durationSec: number;
  tempos: Array<{ t: number; bpm: number }>;
  meters: Array<{ t: number; bar: number; numerator: number; denominator: number }>;
  beats: Array<{ t: number; bar: number; beat: number; downbeat: boolean }>;
  sections: Array<{
    name: string;
    occurrence: number;
    startSec: number;
    endSec: number;
    key?: { tonic: string; scale?: string; tonicPc?: number; scalePcs?: number[] };
  }>;
  chords: Array<{
    startSec: number;
    endSec: number;
    symbol: string;
    degree?: string;
    rootPc?: number;
    bassPc?: number;
    tonesPc: number[];
  }>;
  tracks: Array<{
    id: string;
    name: string;
    category: 'vocal' | 'lead' | 'chords' | 'arp' | 'bass' | 'drums';
    notes: Array<{
      startSec: number;
      endSec: number;
      midi: number;
      velocity: number;
      chordRole?: 'root' | 'chordTone' | 'tension' | 'nonChord';
      top: boolean;
      lyric?: string;
    }>;
    sustain: Array<{ startSec: number; endSec: number }>;
  }>;
  drumLanes: Array<{
    trackId: string;
    pitch: number;
    label?: string;
    hits: Array<{ t: number; bar: number; step: number; velocity: number; accent: boolean }>;
  }>;
}
```

| 項目                            | 意味                                                                                              |
| ------------------------------- | ------------------------------------------------------------------------------------------------- |
| `title`                         | `CreativeSession.project_name`                                                                    |
| `bar` / `beat`                  | 1 始まり                                                                                          |
| `sections[].occurrence`         | 同名区間の中での 1 始まりの順番                                                                   |
| `chords[].symbol` / `degree`    | 絶対表記（`Bbmaj7(#11)`）と度数表記（`bVImaj7(#11)`）。臨時記号は ASCII の `b` / `#`。§4.3 の表記 |
| `rootPc` / `bassPc` / `tonesPc` | ピッチクラス（0 = C … 11 = B）。`tonesPc` は昇順・重複なし                                        |
| `tonicPc` / `scalePcs`          | 主音とスケール構成音のピッチクラス。`scalePcs` は昇順・重複なしで、スケール未指定のときは省略     |
| `notes[].midi`                  | 出力音高（§4.4）                                                                                  |
| `drumLanes[].pitch`             | 出力音高                                                                                          |
| `hits[].step`                   | 小節頭からの 16 分音符単位の位置（0 始まり）                                                      |

## 4. 生成規則

### 4.1 時間軸

- `durationSec`: Render の Entire Arrangement の終端 Tick を秒にしたもの。`render/mod.rs` の `resolve_range` から `EntireArrangement` の終端計算を `pub(crate) fn entire_arrangement_end_tick(session: &CreativeSession) -> u64` として切り出し、`resolve_range` と共有する。0 のときは `visual export requires a positive-duration clip` で失敗する
- `tempos`: `timebase.tempo_changes` を順に秒へ変換する
- `meters`: `timebase.time_signature_changes` を順に秒へ変換する。`bar` は `tick_to_musical_position` の小節
- `beats`: 小節 1 から、小節頭が終端 Tick 未満の小節まで、各小節の拍子の分子ぶんの拍を `musical_position_to_tick(MusicalPosition { bar, beat, offset: 0 })` で求める。拍子変更で途中から切れる小節では、`musical_position_to_tick` が失敗した拍から後を出さない。`downbeat` は拍 1

### 4.2 セクションと調

- `sections` は `arrangement.regions` の配列順（並べ替えない）。`occurrence` は `render/sections.rs` の `score_ranges` と同じく、配列順に同名を数える
- `key` はリンク済み Score の form 出現から採る。名前と開始 Tick が一致する出現の `tonic` / `scale` を使い、一致が無い区間とリンクが無い Project では持たない。`tonicPc` は `tonic` のピッチクラスで、`tonic` が音名として読めるときだけ持つ
- `scalePcs` は `tonicPc` と `scale` の両方があるとき、そのスケールの構成音をピッチクラスへ展開する。Score の既知 12 スケールの半音オフセットは `score/scale.rs` の定義を共有し、カスタム `scale_definitions` は度数配列を `score::syntax::degree` で変換する。`scale` が未指定のときは推測せず空（JSON 省略）とする
- 突き合わせには `score_yaml/linked.rs` の `LinkedScore` を使う。`load` がリンク済み Score をコンパイルし、`occurrence` で form 出現を、`field` で生の宣言を引く。Score 書き出しだけが使うメソッドは `score_yaml/export.rs` に置く

### 4.3 コード

`arrangement.harmony_events` から、重ならないコードの列を作る。

- 区間の切り直し: すべてのイベントの開始・終了 Tick で時間軸を区切り、区切りごとに、その区切りを含むイベントのうち開始 Tick が最も遅いもの（同じなら ID が小さいもの）を採る。隣り合う区切りが同じイベントなら一つにまとめる
- `tonesPc` / `rootPc` / `bassPc`: `HarmonyChord` の `tones` / `root` / `bass` のピッチクラス

名前が Score 記法かコード記号として読めるコードの `symbol` と `degree` は、入力の経路によらず、`rootPc` と `tonesPc` から組み立てた同じ品質表記を使う（`visual/chord_name.rs`）。保存されている `tones` の綴りは調に合っているとは限らない（例: D♭ 調の `A♭` が `G#`）ので、品質は綴りではなくピッチクラスから読む。

- 各構成音の音程は `root` からの半音差で決め、同じ半音差の読み分けは同じコードのほかの音で決める: 3 は長 3 度があれば `#9`、無ければ短 3 度。6 は完全 5 度があれば `#11`、無ければ `b5`。8 は完全 5 度があれば `b13`、無ければ `#5`。9 は短 3 度と `b5` があり 7 度が無ければ減 7 度、それ以外は 6 / 13 度。1 / 2 / 5 は `b9` / `9` / `11`、10 / 11 は短 / 長 7 度
- 品質の並びは「三和音・6 / 7 度・サス・付加音・括弧」。括弧の中は度数の低い順にカンマで区切る

| 構成                         | 表記                                    | 例                      |
| ---------------------------- | --------------------------------------- | ----------------------- |
| 長三和音 / 短三和音          | なし / `m`                              | `C`、`Cm`               |
| 減三和音 / 増三和音          | `dim` / `aug`                           | `Cdim`、`Caug`、`Caug7` |
| 減七                         | `dim7`                                  | `Cdim7`                 |
| 短三和音＋減 5 度＋短 7 度   | `m7(b5)`                                | `Cm7(b5)`               |
| 7 度                         | `7`、`maj7`（短三和音の長 7 度は `M7`） | `C7`、`Cmaj7`、`CmM7`   |
| 3 度が無く 4 度 / 2 度がある | `sus4` / `sus2`                         | `Csus4`、`C7sus4`       |
| 根音と 5 度だけ              | `5`                                     | `C5`                    |
| 7 度が無い 6 度              | `6`                                     | `C6`、`Cm6`             |
| 6 / 7 度が無い 9 度・11 度   | `add9` / `add11`                        | `Cadd9`、`Cmadd9`       |
| テンション・変化した 5 度    | 括弧                                    | `C6(9)`、`C7(b9,#11)`   |
| 3 度 / 5 度が無い            | 括弧に `omit3` / `omit5`                | `C7(omit5)`             |

| 項目       | 規則                                                                                                                                                                                                                                                                                                                                                             |
| ---------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `symbol`   | ルートの音名＋品質＋（ベースがあれば）`/`＋ベースの音名。Score 記法のルートとベースの音名は、区間の `key` の主音から度数で綴る（`MusicalNoteName::from_interval`。D♭ 調の `5` は `Ab`）。`key` が無いときと、それ以外の記法では `root` / `bass` の綴りを使う。ベースは、Score 記法ではスラッシュがあるときだけ、それ以外では `bass` が `root` と違うときだけ書く |
| `degree`   | ルートとベースのローマ数字＋品質。Score 記法（`score::syntax::chord(name)` が `Ok(Some(_))`）は度数トークンをローマ数字にする（臨時記号はそのまま前に付ける。`b6` → `bVI`）。それ以外は区間に `key` があるときだけ、`rootPc - tonic` と `bassPc - tonic` を下の表で度数にする                                                                                    |
| 名前のまま | 名前がコード記法でない自由なラベル（Score 記法としてもコード記号としても読めないもの。例: `A Blk`）、`root` が無いコードは、`symbol` を `HarmonyChord.name` のままにし、`degree` を持たない                                                                                                                                                                      |

- 度数の表（主音からの半音差）: `0 I`, `1 bII`, `2 II`, `3 bIII`, `4 III`, `5 IV`, `6 #IV`, `7 V`, `8 bVI`, `9 VI`, `10 bVII`, `11 VII`
- コードの開始・終了は、その区間のイベントのものではなく、切り直した区間の Tick を秒にしたもの

### 4.4 トラックとノート

- 対象は Instrument Track のうち、ミュートしておらず、`instrument` があり、その Instrument がバイパスされていないもの。Solo とバス・マスターの状態は見ない
- その Track のミュートしていない MIDI Clip のノートを、`clip.start_tick + note.start_tick` の絶対 Tick に置く
- `loop_enabled` の Clip は、音声エンジンと同じく Clip の長さごとに繰り返す。繰り返しの開始が終端 Tick 未満のものまで出す
- 終端 Tick 以降に始まるノートは除き、終端 Tick を越えるノートの終わりは終端 Tick で切る
- 音高は `InstrumentMidiSettings::output_note` の結果。`None` のノートと、出力音高がキースイッチの音高に当たるノートは除く。演奏可能範囲外のノートは除かない
- ノートの並び順は `(startSec, midi, note id)`。Track は `arrangement.tracks` の順。ノートが 1 つも残らない Track は出さない
- `sustain`: Clip ごとに、`InstrumentControlEvent::SustainPedal { down }` と、`MidiEvent` の Control Change 64（`data2 >= 64` で踏む、それ以外で離す）を Tick 順（同じ Tick は離すが先）に並べ、踏んでから離すまでを区間にする。Clip の終わり（繰り返しではその回の終わり）で閉じる。Track 内で重なる・接する区間は一つにまとめる

### 4.5 ノート単位の意味づけ

`chordRole` は、ノート開始 Tick を含む §4.3 のコードに対して、ノートのピッチクラスとルートとの半音差 `i` で決める。コードが無いノートと、`drums` の Track のノートでは省略する。

| 条件                                                               | 値          |
| ------------------------------------------------------------------ | ----------- |
| `pc == rootPc`                                                     | `root`      |
| 構成音に含まれ、`i` が 3・4・10・11                                | `chordTone` |
| 構成音に含まれ、`i` が 7                                           | `chordTone` |
| 構成音に含まれ、`i` が 6・8、コードが `i = 7` を含まない           | `chordTone` |
| 構成音に含まれ、`i` が 6・8、コードが `i = 7` を含む               | `tension`   |
| 構成音に含まれ、`i` が 9、コードが `i = 10`・`11` を含まない       | `chordTone` |
| 構成音に含まれ、`i` が 9、コードが `i = 10`・`11` のどちらかを含む | `tension`   |
| 構成音に含まれ、`i` が 1・2・5                                     | `tension`   |
| 構成音に含まれない                                                 | `nonChord`  |
| `rootPc` が無く、構成音に含まれる                                  | `chordTone` |
| `rootPc` が無く、構成音に含まれない                                | `nonChord`  |

`top` は、同じ Track で、このノートの開始 Tick に鳴っている（開始 ≤ Tick < 終了）ほかのノートのどれよりも音高が低くないとき `true`。

### 4.6 トラック分類

上から順に、最初に当てはまったものにする。しきい値は `category.rs` の定数に置く。

| 順  | カテゴリ | 条件                                                                                                                                                                                                                                                       |
| --- | -------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1   | `drums`  | `score_instrument` が `kit:` で始まる。または、リンク済み Score の `plan.lanes` に `id == score_instrument` の Lane が 1 つ以上あり、それらの `sources` が 1 つ以上で、すべて `trigger` である。または、§4.4 で残ったノートがすべて `channel == 10` である |
| 2   | `vocal`  | `lyric` を持つノートがある                                                                                                                                                                                                                                 |
| 3   | `bass`   | 同時発音率 < 0.2、かつ（音高の中央値 < 55 または最低音 < 43）                                                                                                                                                                                              |
| 4   | `chords` | 同時発音率 ≥ 0.3、かつ平均音価 ≥ 1 拍                                                                                                                                                                                                                      |
| 5   | `arp`    | 同時発音率 < 0.25、かつ平均音価 ≤ 0.5 拍                                                                                                                                                                                                                   |
| 6   | `lead`   | それ以外                                                                                                                                                                                                                                                   |

- `MidiNote.channel` は 1 始まり。チャンネル 10 は、MIDI データの作者が GM の打楽器チャンネルに書いたという事実として使い、受け手の音源がそれをドラムとして鳴らすかは問わない。MIDI ファイルの取り込みは全トラックを 1 つのノート列にまとめるため、一部だけがチャンネル 10 の Track は当たらない
- GUI・CLI で作った Track は、ノートが既定でチャンネル 1 になり、ドラムであることを示す構造データも正準状態に無いため、チャンネルを指定しない限り 1 に当たらない
- 計算は §4.4 で残ったノート（出力音高・繰り返し展開後）で行う
- 同時発音率: 同じ開始 Tick のノートを 1 打点にまとめ、2 音以上の打点の数を打点の数で割る
- 音高の中央値: 昇順に並べた `(n - 1) / 2` 番目（0 始まり）
- 平均音価: `duration_ticks / ppq` の平均

### 4.7 ドラムレーン

- `drums` の Track のノートを、Track と出力音高の組ごとに 1 レーンにする。並びは Track の順、同じ Track の中は音高の昇順
- `label`:
  - キットの Track（`kit:<id>`）: リンク済み Score の `plan.kit_members` で `<id>` に属するメンバーのうち、`plan.instruments` の `trigger_note_midi` がそのレーンのノートの元の音高（`MidiNote.note`）と一致するもの。複数あれば ID が最小のもの
  - それ以外の `drums` の Track: `score_instrument`
  - リンクが無い、または一致が無いときは持たない
- `drums` の Track のノートは `tracks[].notes` にも出す
- `bar`: `tick_to_musical_position` の小節
- `step`: `(tick - 小節頭の Tick) * 4 / ppq`（切り捨て）
- `accent`: `velocity >= 110`

## 5. Score 取り込みの和声の綴り

`score_yaml/import.rs` の `harmony_events` は、和声の音名をシャープだけの表（`C`, `C#`, …, `A#`, `B`）で作っている。主音 F の `4:maj7` のルートは `Bb` ではなく `A#` になる。構成音は `syntax::voicing` で床 48 に並べた実音から作られ、分数でないコードにもベースが入る。音高は正しいので演奏は変わらないが、正準状態に残る音名と構造が `HarmonyChord::resolve` の作る和声と食い違っている。

### 5.1 規則

| 値      | 規則                                                                                                           |
| ------- | -------------------------------------------------------------------------------------------------------------- |
| `root`  | セクションの主音名（`Occurrence.tonic`）から、ルートの度数（1〜7）と、主音からの半音数を 12 で割った余りで綴る |
| `bass`  | 分数コードのときだけ、主音名から `/` の後の度数と半音数で綴る。分数でないときは `None`                         |
| `tones` | `root` から、`syntax::Chord` の構成音（ルートを含む、正規化後の定義順）の度数と半音数で綴る                    |
| `name`  | 今と同じ Score のコード記法                                                                                    |

例: 主音 Eb の `b6:maj7` は root `Cb`、tones `Cb, Eb, Gb, Bb`、bass なし。主音 F の `4:maj7/5` は root `Bb`、bass `C`。

- 綴りは `MusicalNoteName::from_interval` で行う。二重臨時記号を超える綴りになるコードは、取り込みエラー（`sections.<name>.chords`、`chord spelling requires more than two accidentals`）とする
- `harmony realize` は `bass` が無い和声を構成音の並びのまま配置するので、Score 由来の和声も CLI で入れた和声と同じ配置になる

### 5.2 変更箇所

| 箇所                                           | 変更                                                                                                                                                                                                                                      |
| ---------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `riffra-core` `MusicalNoteName::from_interval` | `pub(crate)` から `pub` にし、doc comment と `# Errors` を付ける                                                                                                                                                                          |
| `score/syntax.rs` `Chord`                      | ルートとベースの度数（1〜7）を `pub(crate) root_step: u8` / `pub(crate) bass_step: u8` として持ち、`slash_bass` を `pub(crate)` にする。構成音の度数と半音数を返す `pub(crate) fn tones(&self) -> impl Iterator<Item = (u8, i32)>` を足す |
| `score_yaml/import.rs` `harmony_events`        | §5.1 の規則で作る。シャープだけの表と `syntax::voicing` の使用をやめる                                                                                                                                                                    |

保存済みの Project は書き換えない。リンクした Score を `rebuild-score` すれば、同じ関数を通って正しい綴りになる。

## 6. 置き場所

`crates/riffra-runtime/src/visual/` に置く。リンク済み Score のコンパイル結果を使うため Runtime 層にする。`VisualSnapshot` と配下の型は `ControlOutput::VisualSnapshot` として IPC に出るため `pub`、組み立てと書き出しは `pub(crate)` 以下。

| ファイル        | 内容                                                                    |
| --------------- | ----------------------------------------------------------------------- |
| `mod.rs`        | `VisualSnapshot` の型、`export`、組み立て（時間軸・セクション・ノート） |
| `harmony.rs`    | コードの切り直し、`degree` / `symbol`、`chordRole`                      |
| `chord_name.rs` | ピッチクラスからの品質表記                                              |
| `category.rs`   | トラック分類                                                            |
| `drums.rs`      | ドラムレーン                                                            |

単体テストは各ファイル内に置く。

## 7. テスト観点

| 観点                | 置き場所                | 確かめること                                                                                                                                                                                                                         |
| ------------------- | ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 和声の綴り          | `score_yaml/import.rs`  | 主音 Eb の `b6:maj7` → root `Cb`・tones `Cb, Eb, Gb, Bb`・bass なし。主音 F の `4:maj7/5` → root `Bb`・bass `C`。既存の取り込みテストの期待値もこれに合わせる                                                                        |
| 時間軸              | `visual/mod.rs`         | テンポ変更・拍子変更をまたぐ拍とノートが正しい秒になる                                                                                                                                                                               |
| 調                  | `visual/mod.rs`         | リンク済み Score の転調で区間ごとの `key` が変わり、リンクが無いと `key` を持たない                                                                                                                                                  |
| 実際に鳴る音        | `visual/mod.rs`         | ミュート・バイパス・キースイッチが除かれ、トランスポーズとループの繰り返しが反映される                                                                                                                                               |
| サステイン          | `visual/mod.rs`         | Sustain Pedal と CC64 が区間になり、Clip の終わりで閉じる                                                                                                                                                                            |
| コード              | `visual/harmony.rs`     | 重なるイベントが切り直される。Score 記法とコード記号の入力が同じ `degree` / `symbol` になる。調に合わない綴りで保存された Score 記法は区間の調で綴られ、ルートと同じベースは書かない。自由なラベルと `root` が無いコードは名前のまま |
| 品質表記            | `visual/chord_name.rs`  | §4.3 の表の各行。調に合わない綴りで保存された構成音からも同じ品質を読む                                                                                                                                                              |
| `chordRole` / `top` | `visual/harmony.rs`     | §4.5 の表の各行。保持中の和音の上で始まる旋律が `top` になる                                                                                                                                                                         |
| 分類                | `visual/category.rs`    | 各カテゴリに当てはまる Track（`drums` はキット・トリガー演奏・全ノートがチャンネル 10 の 3 通り）と、一部のノートだけがチャンネル 10 で `drums` にならない Track、どれにも当たらない Track                                           |
| ドラム              | `visual/drums.rs`       | キットの Track が音高ごとのレーンになり `label` が入る。4/4 と 6/8 で `step` が正しく、`accent` が分かれる                                                                                                                           |
| 命令                | `dispatcher/project.rs` | 書き出した JSON を読み直すと Project の内容になり、2 回書き出すと同じバイト列になる                                                                                                                                                  |
