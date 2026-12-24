# 音の途中経過の観測と、演奏・ミックスの書き出し 設計書

曲の中で起きていること（どのエフェクトが音をどう変えたか、コンプレッサーがいつどれだけ下げたか、音源がどう操作されたか）を、制作の判断にも映像の材料にも使える形で取り出せるようにする。

型名・行の位置は `002de1e2` のコードで確かめた。

---

## 1. 目的と全体の形

### 1.1 使い道

| 取り出すもの                                                | 制作での使い道                                                                                                  | 映像での使い道                         |
| ----------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------- | -------------------------------------- |
| 全 Track・Bus・Master の同時 Capture                        | どの Track が Bus や Master を押しているかを、同じ条件で一度に比べる                                            | Track ごとの動きを描く                 |
| エフェクト前後の Capture                                    | そのエフェクトが音量・帯域をどう変えたかを確かめる。画面を見られない CLI / MCP の利用者には唯一の確認手段になる | 潰れた分・削れた帯域を差として描く     |
| ゲインリダクションの時系列と集計                            | コンプレッサー・リミッター・ゲートの効きすぎ、効いていないことを区間ごとに判断する                              | 下げた量を動きとして描く               |
| 1 楽器の演奏イベント                                        | 実際のフレーズを鳴らしながら Sonalloy の音源定義を直す。Project を作り直さずに試せる                            | 音源内部の値を観測する                 |
| `visual.json` の `production`（演奏の操作・ミックス・配線） | 主目的ではない。個々の値は `mixer get`・`automation evaluate`・`score inspect` で得られる                       | 演奏操作・音量の動き・信号の流れを描く |
| プラグイン未登録での `score inspect`                        | プラグインの無い環境でも譜面と構成を読める                                                                      | 映像用の環境で構成を読める             |

### 1.2 責務の境界

| 主体     | 持つもの                                                                              | 持たないもの                                 |
| -------- | ------------------------------------------------------------------------------------- | -------------------------------------------- |
| Rust     | 対象の指定と検証、集計、結果の契約、演奏の展開                                        | 音の処理途中の信号                           |
| C++      | 処理途中の信号とゲインリダクションの採取、遅延の整合、ファイルへの書き込み            | 対象の名前や所属の解釈                       |
| Sonalloy | 音源内部の値（`render events --trace-output`）、Layer ごとの音（`--layer-stems-dir`） | Riffra のミックス                            |
| 映像側   | WAV からの波形・スペクトルの計算、描画                                                | テンポ・スウィング・オートメーションの再計算 |

### 1.3 実装の順序

全体を 1 つの変更として仕上げる。2 章から 5 章は互いに依存しないが、4 章は 3.1 の演奏の展開を使うので 3 章の後に実装する。

---

## 2. Capture

### 2.1 対象

`crates/riffra-api/src/params/runtime.rs` の `CaptureTarget` を次の形にする。`Track`・`Bus`・`Master` の JSON は変えない。

```rust
#[serde(deny_unknown_fields, tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(rename_all_fields = "camelCase")]
pub enum CaptureTarget {
    /// Track output after its effects, fader, and pan.
    Track { id: TrackId },
    /// Signal entering the Track's effect chain: its instrument or Clips.
    TrackSource { id: TrackId },
    Bus { id: String },
    Master,
    /// Main input one effect receives.
    EffectInput { device_id: DeviceId },
    /// Output of one effect, before the owning channel's fader.
    EffectOutput { device_id: DeviceId },
}
```

Device ID は Project 内で一意なので、持ち主は指定させない。Rust が `Arrangement::effect_device` と同じ走査で持ち主を引く。

最初のエフェクトの `effectInput` は `trackSource` と同じ信号になる。それでも `trackSource` を置くのは、エフェクトのない Track でも音源の音を取れ、エフェクトの追加や並べ替えで指定が変わらないため。

`RenderCaptureParams` は次の形にする。

```rust
pub struct RenderCaptureParams {
    /// Individual outputs to capture.
    #[serde(default)]
    pub targets: Vec<CaptureTarget>,
    /// Adds every Track output in arrangement order.
    #[serde(default)]
    pub all_tracks: bool,
    /// Adds every Group and Return output in mixer order.
    #[serde(default)]
    pub all_buses: bool,
    /// Native effects whose gain reduction is recorded beside the WAVs.
    #[serde(default)]
    pub gain_reduction: Vec<DeviceId>,
    /// Records every processed native effect that reports gain reduction.
    #[serde(default)]
    pub all_gain_reductions: bool,
    #[serde(default)]
    pub range: RenderRange,
    pub output_directory: Option<String>,
}
```

### 2.2 検証と展開

`validate_capture_targets` を `resolve_capture(session, work, params) -> Result<ResolvedCapture, String>` に置き換え、`validate_capture_params` と `render_capture_pending` の両方がこれを使う。`ResolvedCapture` は展開後の `targets: Vec<CaptureTarget>` と `gain_reductions: Vec<DeviceId>` を持つ。対象の順は、`all_tracks` の Track、`all_buses` の Bus、`targets` の指定順とする。

| 条件                                                                                              | エラー文                                                                                           |
| ------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| 展開後に 0 件                                                                                     | `capture requires at least one target`                                                             |
| `all_tracks` と `targets` の `track` を併用                                                       | `allTracks already includes every Track output`                                                    |
| `all_buses` と `targets` の `bus` を併用                                                          | `allBuses already includes every Bus output`                                                       |
| 重複                                                                                              | `capture targets must be unique`（今のまま）                                                       |
| 存在しない Device                                                                                 | `capture effect '{id}' does not exist; Device IDs are in track list and mixer get`                 |
| `gain_reduction` の Device が内蔵エフェクトでない、またはカタログの `reports_gain_reduction` が偽 | `effect '{id}' does not report gain reduction`                                                     |
| `gain_reduction` の Device がバイパス中                                                           | `effect '{id}' is bypassed`                                                                        |
| `gain_reduction` の重複                                                                           | `gain reduction devices must be unique`                                                            |
| `all_gain_reductions` と `gain_reduction` を併用                                                  | `allGainReductions already includes every effect that reports gain reduction`                      |
| `trackSource`・エフェクト位置・`gain_reduction` の持ち主が、この Render で処理されない            | `'{持ち主の名前}' is not processed in this render: it is muted, outside the solo, or has no input` |

- **件数の上限は設けない。** `render stems --all-tracks` は同じ `prepareOutputCapture` を上限なしで使っており、対象ごとに持つのは 1 ブロック分のバッファと遅延だけである。`apps/cli/src/args.rs`、`validate_capture_targets`、`ExecutionGraphDecoder.h` の判定と、`RenderCaptureParams` の `schemars(length)` を消す。
- `all_tracks` は、無音になる Track や Clip のない Track も含める。Clip がなくても、外部音声や自前の楽譜で鳴る Track があるため。
- **処理されないチャンネルのエフェクトは観測できない。** `build_render_plan_with_required` は、信号の通らない Track の音源とエフェクト、Mute した Bus と入力のない Bus のエフェクトを実行グラフから外す。無音の WAV を成功として返すと「エフェクトが音を消した」と区別できないので、失敗にする。判定は、Track が `processing_track_ids_with_required`（`required_tracks` を渡した結果）、Bus が同関数内の `on_path_buses` の計算と同じでなければならない。後者を `processing_bus_ids(session, work, tracks)` に切り出し、両方から使う。Solo の外でも Sidechain・外部音声の送り元として処理される Track は、実際の信号があるので観測できる。
- `all_gain_reductions` は、処理されないチャンネルとバイパス中のエフェクトを除く。0 件ならエラーにせず空にする。
- `required_tracks` に渡すのは今のまま `Track` だけとする。
- プラグインが見つからず実行グラフから外れたエフェクトを指定したときは、`build_render_plan_with_required` の後でグラフの Device ID と照合し、`capture effect '{id}' is unavailable: its plugin is missing` で失敗させる。

### 2.3 取り出す信号の意味

| 対象                                           | Mute・Solo                                 | 含むもの                                                                              |
| ---------------------------------------------- | ------------------------------------------ | ------------------------------------------------------------------------------------- |
| `track` / `bus` / `master`                     | 反映する（今のまま）                       | 今のまま                                                                              |
| `trackSource` / `effectInput` / `effectOutput` | 上流の Mute・Solo を反映した、処理中の信号 | フェーダー・パン・グローバルフェードより前。Master のエフェクトは Master ゲインより前 |

`effectInput` は、Sidechain 整合用の遅延を通した後の、エフェクトが実際に受け取る主入力とする。すべての WAV は Master 出力と同じ時刻にそろえる。

### 2.4 C++

契約（`crates/riffra-engine/src/execution/contract.rs`）の `OfflineRenderOutput` を次の形にし、`npm run gen:contracts` で生成する。

```rust
pub enum OfflineRenderOutput {
    Mixdown { destination: String },
    Capture {
        outputs: Vec<OfflineCaptureOutput>,
        gain_reductions: Vec<OfflineGainReductionOutput>, // { device_id: DeviceId, destination: String }
    },
}
```

`Stems` と `OfflineStemOutput` は消す。C++ の Stem 出力は、対象が Track だけの Capture と同じ `prepareOutputCapture`・同じバッファ・同じ書き込みで、違いは使われない Master バッファにゲインを掛けないことだけである。残すと、出力先の作成・検証・ファイルの追加が Capture と二重のままになる。Rust の `render stems` は対象の選び方・無音の Track の扱い・Remix 用の情報という固有の役割を持つので、結果の型と命令は変えず、エンジンへの要求だけを `CaptureTarget::Track` の Capture にする。

`OfflineRenderTarget` も `Mixdown` と `Captures { outputs, gain_reductions }` の 2 つにする。要求の形が変わるので `SIDECAR_PROTOCOL_VERSION` を 1 上げる。

**信号の採取**

1. `OfflineCaptureKind` に `trackSource`・`effectInput`・`effectOutput` を足す。
2. `PluginChain::Device` に `std::unique_ptr<juce::AudioBuffer<float>> inputTap, outputTap` を足す。`const juce::AudioBuffer<float>* PluginChain::prepareTap(const juce::String& deviceId, PluginChainTapPoint point, int blockSize)` が確保して返す。Device がなければ `nullptr`。
3. `PluginChain::process` は、`inputTap` があれば整合遅延後の `deviceInput` を `device.effect->process` の直前に、`outputTap` があれば `targetChannels` を直後に写す。チェーンは同じ作業バッファを上書きしながら進むので、後からは取れない。通常再生ではどちらも `nullptr` で、確保もコピーも起きない。
4. `TimelineEngine::OutputCapture` を `{ const juce::AudioBuffer<float>* source; const TrackRuntime* mutedBy; MixRouteDelay delay; scratch; output; }` に変える。`source` は `track` なら `trackOutputBuffer`、`trackSource` なら `mixBuffer`、`bus` なら `MixerChannel::output`、エフェクトなら上のタップ。`mutedBy` は `track` のときだけ設定する。`master` は今のまま、Master ゲインを掛けた最終出力から書くので `source` を持たない。
5. `processTracks` と `mixProductionOutput` にある 2 つの採取ループを消し、`mixProductionOutput` の最後（Master 処理の後）の 1 つにまとめる。参照する全バッファは次のチャンクの先頭まで上書きされない。

**遅延**

`prepareOutputCapture` で、その信号が背負っている遅延 `L` を求め、`summary.maximumLatencySamples - L` だけ遅らせる。

| 対象            | `L`                                                                                                                |
| --------------- | ------------------------------------------------------------------------------------------------------------------ |
| `track` / `bus` | 今のまま（`routeLatencySamples` / `outputLatency`）                                                                |
| `trackSource`   | チェーン基準 `B`                                                                                                   |
| `effectInput`   | `B` + 前にある各 Device の `latencySamples()` と `effectAlignment.delaySamples()` の合計 + 自分の `delaySamples()` |
| `effectOutput`  | `effectInput` の値 + 自分の `latencySamples()`                                                                     |

`B` は、Track が `routeLatencySamples - effectLatencySamples()`、Bus が `inputLatency`、Master が `masterInputLatency`。チェーン内の合計は `prepareDeviceAutomation` の `findEffect` が同じ計算をしているので、`PluginChain::inputLatencySamples(deviceId, alignment)` に切り出して両方から使う。

**ゲインリダクションの採取**

`native/audio-engine/src/effects/GainReductionTrace.h`（L2）に、確保済みの区間へ書き込むだけのクラスを置く。

```cpp
class GainReductionTrace final {
public:
    GainReductionTrace(std::int64_t startSample, std::int64_t frames, int hopFrames);
    /// Adds one processed segment that starts at `contentSample` of the song.
    void record(std::int64_t contentSample, int samples, InternalGainReduction reduction) noexcept;
    // peakDb() / averageDb(): one value per hop
};
```

- `hopFrames` は `32 * max(1, round(sampleRate / 250 / 32))` とする（48 kHz で 192、毎秒 250 点）。
- `InternalEffectRuntime` に `void attachGainReductionTrace(GainReductionTrace*, std::int64_t contentLatency) noexcept` を足す。付いているときは、`process` 内の区間ごとに `processor->consumeGainReduction()` を呼び、`timelineSample + offset - phase - contentLatency` の位置へ記録する。`phase` は制御グリッド（32 サンプル）内の位置なので、これはその区間が属するマスの先頭になる。区間の先頭をそのまま使うと、ブロックの境目で分かれた後半が隣の hop に入り、結果がブロック長で変わる。時刻の誤差は 32 サンプル未満で、hop の 1/6 以下に収まる。付いていないときは今のまま、ブロックの最後に 1 回だけ呼ぶ。
- `playing` が偽の処理は、値を取り出して捨てる。プラグインの準備運転（`warmUpPluginDevices`）は `timelineSample = 0`・`playing = false` で同じエフェクトを通すので、記録すると曲頭の値が汚れる。
- `contentLatency` は、チェーン先頭からその Device の出力までの遅延（`inputLatencySamples` + 自分の `latencySamples()`）。`timelineSample` はすでに `B` を引いた値なので、これで WAV と同じ時刻になる。リミッターは遅らせた音に下げ幅を掛けるので、出力側の時刻が正しい。
- `peakDb` は hop 内の最小値、`averageDb` はサンプル数で重み付けした平均。範囲外の区間は捨てる。
- `OfflineRenderer` がトレースを持ち、WAV と同じ `.partial` → 確定・失敗時削除の手順で JSON を書く。形は契約型 `GainReductionTrace` として Rust に定義し、生成したコーデックで符号化する。

```json
{
  "schemaVersion": 1,
  "deviceId": "score:device:master:effect:glue",
  "sampleRate": 48000,
  "frames": 7243200,
  "hopFrames": 192,
  "peakDb": [0.0, -1.2],
  "averageDb": [0.0, -0.8]
}
```

値は 0 以下の dB。`i` 番目は WAV の `i * hopFrames` フレームから始まる区間を表す。検出器が求めた下げ幅であり、メイクアップゲインと、エフェクトの `mix` で戻る原音は含まない。

対象は `reports_gain_reduction` が真の `compressor`（両モード）・`gate`・`limiter` とする。いずれも同じ計測を持つ。

### 2.5 結果

`RenderCaptureResult` に `gain_reductions: Vec<RenderGainReduction>` を足す。

```rust
pub struct RenderGainReduction {
    pub device_id: DeviceId,
    pub name: String,
    pub path: String,
    pub summary: GainReductionSummary,
    /// Per-Score section occurrences; empty when the Project is not linked to a Score.
    pub score_sections: Vec<GainReductionSection>, // { name, occurrence, complete, summary }
}

pub struct GainReductionSummary {
    /// Deepest reduction in dB, zero or below.
    pub peak_db: f64,
    pub average_db: f64,
    /// Share of the time the reduction was at least 0.5 dB.
    pub active_ratio: f64,
}
```

- 集計は Rust が JSON を読んで行う。`average_db` は `averageDb` の hop 長による重み付き平均、`active_ratio` は `averageDb <= -0.5` の hop の割合。区間は `sections::SectionPlan` の `score_sections` の秒を使い、hop の開始時刻で割り当てる。
- ファイル名は `output_filename("gain-reduction", index, name)` の拡張子を引数にし、`.json` にする。
- エフェクト位置の `RenderCapture.name` は `{持ち主の名前} - {エフェクト名} input` / `output`、`trackSource` は `{Track 名} source` とする。Master の持ち主名は `Master`。
- `exportedDirectory` へのコピー、`render export`、`render delete` は、WAV と同じくこの JSON も扱う。`history.rs` の `StoredCaptures` に `#[serde(default)] gain_reductions` を足し、`managed_wav` は拡張子を問わない `managed_file` に改名する。
- `LevelSource` に `TrackSource`・`EffectInput`・`EffectOutput` を同じ形で足し、`CaptureTarget` からの変換は `impl From<CaptureTarget> for LevelSource` の 1 か所にする。`resolve_measurement_sources` の `_ => None` は全列挙に直し、`track_id` を付けるのは `Track` だけにする。`trackSource` やエフェクト位置に付けると、Track の出力と取り違える。
- `agent_response.rs` の `omit_stem_section_measurements` を `omit_section_measurements` に改名し、Capture の各 `measurements` にも適用する。28 対象では区間別の測定だけで応答が膨らむ。区間別の値は `render.json` に残り、`gainReductions[].scoreSections` は省かない。

### 2.6 CLI と MCP

| 引数                                                         | 内容                                                                                                |
| ------------------------------------------------------------ | --------------------------------------------------------------------------------------------------- |
| `--all-tracks` / `--all-buses`                               | 全 Track / 全 Bus                                                                                   |
| `--track-source <TRACK_ID>`                                  | エフェクト前。繰り返し可                                                                            |
| `--effect-input <DEVICE_ID>` / `--effect-output <DEVICE_ID>` | エフェクトの直前 / 直後。繰り返し可                                                                 |
| `--gain-reduction <DEVICE_ID>`                               | 下げ幅の時系列。繰り返し可                                                                          |
| `--all-gain-reductions`                                      | 下げ幅を報告する全エフェクト。効きすぎの場所をまだ知らないときに使う                                |
| `--section <名前> --occurrence <n>`                          | `render start` / `render stems` と同じ指定。`render_range` は対応済みで、Capture だけが渡していない |

MCP の `render` / `capture` は params のスキーマから自動で同じ指定を受ける。`render` の説明文に、エフェクト前後の比較とゲインリダクションの用途を足す。

`analysis levels` は対象数 × グリッド数を 4096 に制限している。この上限は変えない。多数の対象を細かく見るときは `source` で 1 つずつ指定する。

### 2.7 テスト

| 場所                      | 観点                                                                                                                                                                                                                                                   |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `TimelineMixTest.cpp`     | 遅延のある内蔵エフェクト（`limiter`）を 2 段重ね、`trackSource`・各段の前後・`master` のインパルス位置が一致する。前段の `effectOutput` と次段の `effectInput` が一致する                                                                              |
| `TimelineMixTest.cpp`     | 全エフェクトがバイパスなら前後が一致する。対象を足しても Master の出力がビット単位で変わらない                                                                                                                                                         |
| `MixerRoutingTest.cpp`    | Bus と Master のエフェクト前後が取れる                                                                                                                                                                                                                 |
| `OfflineRendererTest.cpp` | 一定振幅の入力で、`compressor`（`clean`）の下げ幅が `threshold`・`ratio` から求めた値に落ち着く。無音で 0 dB。ブロック長 64 と 512 の時系列が 0.001 dB 以内で一致する。32 の倍数でない遅延を前段に置いて確かめる。準備運転の後でも曲頭の値が変わらない |
| `render/mod.rs`           | 2.2 の表の各エラーと、展開の順。Mute した Bus と Solo の外の Track のエフェクトが失敗し、`all_gain_reductions` では除かれる。集計と区間の割り当て。`render stems` が Track の Capture として要求される                                                 |
| `render/history.rs`       | JSON を含む Capture の書き出しと削除                                                                                                                                                                                                                   |

既存の `capture requires 1 to 16 targets` を前提にしたテストは、上の検証テストに置き換える。

### 2.8 完了の条件

- 「ねごと」の全 21 Track・6 Bus・Master を、CLI と MCP の 1 回の指定で取れ、`analysis levels` に `renderId` を渡せる。所要時間を、同じ曲の 16 対象の時間と並べて測る
- 全 WAV の長さ・サンプルレート・開始位置がそろう
- growl の `trackSource` と `OTT` の直後を 1 回で取れる
- Master の `glue` のゲインリダクションが、区間ごとの集計つきで得られる

「ねごと」は VST3 の OTT を使うので、OTT をスキャン済みの DataRoot のコピーで確かめる。本番の DataRoot は使わない。

---

## 3. 演奏イベントの書き出し

### 3.1 演奏の展開

`crates/riffra-score/src/playback.rs` を新設し、1 Track の Clip を曲頭からの絶対 tick の演奏に展開する。`visual`、`production`、イベント書き出しがこれを共有する。

```rust
pub(crate) struct Playback<'a> {
    pub(crate) passes: Vec<ClipPass<'a>>,  // Clip の 1 回分
    pub(crate) notes: Vec<PlayedNote<'a>>, // start_tick, end_tick, output midi, &MidiNote
}

pub(crate) enum ControlValue<'a> {
    Sustain(bool),
    PitchBend(f32),
    ModWheel(f32),
    Aftertouch(f32),
    Parameter { id: &'a str, value: f32 },
    ParameterRamp { id: &'a str, ramp: Ramp }, // from, to, end_tick, scale
    ControlChange { number: u8, value: u8 },
}

pub(crate) fn expand<'a>(arrangement: &'a Arrangement, track: &TrackId, instrument: &TrackInstrument, end_tick: u64) -> Playback<'a>;
pub(crate) fn controls<'a>(arrangement: &'a Arrangement, track: &TrackId, parameters: Option<&Parameters>, end_tick: u64) -> Result<Vec<PlayedControl<'a>>, String>;
```

音符と操作の展開を分ける。操作の展開には音源の `Parameters`（既定値と `scale`）が要り、編集のたびに走る `visual` の `tracks()` に `sonalloy` の実行を持ち込まないため。

- `visual/mod.rs` の `tracks()` にある Clip の選別、`passes`、移調、キースイッチ除外をここへ移し、`tracks()` は `expand` の `notes` から `VisualNote` を作る。Mute とバイパスの判定は呼び出し側に残す。`visual.json` の出力は 1 バイトも変えない。`sustain_ranges` は今の規則のまま `visual` に残す。
- 生の MIDI イベントは、音声エンジンと同じ規則で値に直す（`SonalloyInstrumentRuntime::appendMidiBytes`）。CC64 は 64 以上で `Sustain(true)`、CC1 は `値 / 127` の `ModWheel`、Channel Pressure は `値 / 127` の `Aftertouch`、Pitch Bend は `(14bit 値 - 8192) / 8192`。その他の CC は `ControlChange`。
- `InstrumentControlEventKind::ControlChange` も、番号 1 と 64 は同じ規則で `ModWheel` と `Sustain` にする。
- 並びは `MidiScheduler` と同じ、tick → 種別（Note Off → ペダル → その他の操作 → Note On）→ Clip の順 → ループの回 → `source_order` とする。
- `ParameterRamp` の動きは音声エンジンと Sonalloy に合わせる。始まりは Clip に書かれた `from_value` ではなく、その時点の値（まだ操作がなければ音源定義の既定値）。途中の値は、Parameter の `scale` が `log2` なら対数、それ以外は直線で補間する。既定値と `scale` は `sonalloy instrument inspect` から得る。
- `ParameterRamp` は Clip の終わりでは切れず、曲または範囲の終端で切る。切ったときは、その時刻の補間値を終点にする。

### 3.2 コマンド

`project.export-events`（ProjectCommand、`project(long)`）を足す。

```rust
pub struct ProjectExportEventsParams {
    /// JSON file to create; it must not exist.
    pub path: PathBuf,
    pub track_id: TrackId,
    #[serde(default)]
    pub range: RenderRange,
    /// Defaults to 48000.
    pub sample_rate: Option<u32>,
}

pub struct EventsExport {
    pub path: String,
    /// Definition the Track plays, ready for `sonalloy render events`.
    pub definition_path: String,
    pub sample_rate: u32,
    pub duration_frames: u64,
    /// Constant tempo to pass as `--tempo`: the tempo at the range start.
    pub tempo_bpm: f64,
    pub note_count: usize,
    pub warnings: Vec<String>,
}
```

CLI は `project export-events <PATH> --track-id <ID> [--section <名前> --occurrence <n> | --start <pos> --end <pos> | --range loop-range] [--sample-rate <HZ>]`、MCP は `project` ツールの `export_events`。範囲の解決は `render/mod.rs` の `resolve_range` を `pub(crate)` にして使い、実装は `crates/riffra-score/src/events.rs` に置いて解決済みの tick を渡す。

### 3.3 規則

| 項目                          | 規則                                                                                                                                                                                                                                                                                                                                                                                      |
| ----------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 対象                          | 内蔵音源（`TrackInstrumentSource::Internal`）の Track。VST3・オーディオ・音源なし・音源バイパスは `track '{id}' has no built-in instrument to export events for` で失敗する。Score の Kit は必ず VST3 なので、この規則に含まれる                                                                                                                                                          |
| Mute                          | 無視する。Track を名指しした書き出しなので、Mute 中でも書き出す                                                                                                                                                                                                                                                                                                                           |
| 定義のパス                    | `BuiltInPreset` はカタログの定義ファイル、`UserSnapshot` は `project-instruments/<snapshotId>/definition.json`。`BuiltInInstrumentDefinition` に `definition_path` を足す                                                                                                                                                                                                                 |
| フレーム                      | 曲頭からの位置をそれぞれフレームへ丸め、範囲の開始のフレームとの差をとる。エンジンが曲頭からの位置を丸めるため、範囲の開始からの長さを丸めると 1 フレームずれる                                                                                                                                                                                                                           |
| `duration_frames`             | 範囲のフレーム数 + 1。Sonalloy は `duration_frames` 以上の位置のイベントを受け付けず、範囲の終端で終わる Note Off が落ちるため                                                                                                                                                                                                                                                            |
| Note                          | 範囲内で始まるものだけ。終端は範囲の終わりで切る。`note_id` はエンジンと同じ採番にする（Track の全 Clip を Project の順に、Mute 中の Clip と音域外で鳴らない Note も含めて 0 から数え、ループの回ごとに Track の Note 総数を足す）。Sonalloy はノイズや位相の乱数を `note_id` から作るため、違う番号では曲と違う音になる。開始と終了が同じフレームになるときは終了を 1 フレーム後ろにする |
| 範囲より前から鳴っている Note | 書かず、件数を `warnings` に入れる                                                                                                                                                                                                                                                                                                                                                        |
| 範囲の開始時点の操作          | 操作の種類・Parameter ごとに、開始以前の最後の値をフレーム 0 に置く。途中のランプは、フレーム 0 で補間値へ移る 1 フレームのランプと、フレーム 1 からの残りのランプに直す（値の変更は滑らかに効くため、同じフレームに置くとランプが古い値から始まる）。操作されていない種類は書かない                                                                                                      |
| `ControlChange`               | 書かない。Sonalloy の入力にない                                                                                                                                                                                                                                                                                                                                                           |
| 範囲内のテンポ変更            | `warnings` に `the range changes tempo; tempo-synced modulation follows {bpm} BPM only`                                                                                                                                                                                                                                                                                                   |
| 定義の食い違い                | Project に保存された定義と `definitionPath` の中身が違うときは `warnings` に入れる。鳴るのは保存された方                                                                                                                                                                                                                                                                                  |
| 外部音声を受ける Track        | `warnings` に `the instrument takes external audio; render its source Tracks and pass them with --audio-input`                                                                                                                                                                                                                                                                            |

同じフレームに落ちたイベントは 3.1 の並びのまま書く。ただし Sonalloy は同じフレームのペダルを Note Off より先に適用し、エンジンが先に切る Note まで伸ばすため、Note Off と同じフレームで踏むペダルは 1 フレーム後ろへ置く。ファイルは `riffra_host` の原子的書き込みで作り、既存なら `events file already exists: {path}` で失敗する。

### 3.4 テストと完了の条件

- スウィング、`offset_quarters`、テンポ変更、拍子変更、同じ時刻の複数操作を含む Score で、イベントの並びとフレームを確かめる。
- 範囲の途中から書き出したとき、最初の Note より前に、全曲で書き出したときと同じ Macro・Mod Wheel・Pitch Bend・ペダルの値がある。ランプの途中から始まる場合を含む。
- 「ねごと」の growl を全曲と `drop_1a` で書き出し、`sonalloy render events` が `--trace-output` と `--layer-stems-dir` を付けても成功する。全曲の Note 数・高さ・開始時刻が `visual.json` と一致する。
- 「ねごと」の内蔵音源の全 Track で、書き出したイベントを `--block-size 512` で鳴らした WAV が、全曲の `trackSource` の Capture と一致する。範囲の途中からの書き出しは、Note のフレームが全曲の書き出しと一致する（音源の中で鳴らし始めからの時間に従って動く部分は一致しない）。

---

## 4. `visual.json` の `production`

### 4.1 置き場所

`project export-visual` が書く `visual.json` に、`production` という項目を足す。ファイルは増やさない。1 曲のデータは 1 つのファイルで完結し、読む側は Track の ID で中をたどれる。

`VisualSnapshot` は変えず、書き出しのときだけ外側の型で包む。

```rust
/// Everything an exported `visual.json` holds.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VisualDocument {
    #[serde(flatten)]
    snapshot: VisualSnapshot,
    production: ProductionSnapshot,
}
```

- Showcase が受け取る `project.visual-snapshot` は `VisualSnapshot` のままで、`production` は型にも現れない。`production` の `initial` を求めるには `sonalloy` の実行が要り、編集のたびに作り直す応答には入れられない。
- 書き出したファイルには `production` が必ずある。省略と未設定の区別に迷う状態を作らない。
- 既存の項目の名前と意味は変わらないので、`schemaVersion` は 1 のままにする。

項目を `production` の内と外に分ける基準は、音源・エフェクト・ミックスを取り替えたときに意味が変わるかどうかとする。

| 置き場所     | 入れるもの                                         | 例                                                               |
| ------------ | -------------------------------------------------- | ---------------------------------------------------------------- |
| 今の項目     | 取り替えても意味が変わらないもの。何が演奏されるか | 音符、歌詞、ペダル、コード、調、区間、拍                         |
| `production` | それらが決まって初めて意味を持つもの。どう鳴らすか | Mod Wheel、Pitch Bend、Macro、音量の動き、配線、エフェクトの設定 |

ペダルはどの音源でも音符を伸ばす操作なので、今の `sustain` のままにする。Pitch Bend は、同じ値でも何セント動くかを音源が決めるので `production` に置く。音の測定値（ゲインリダクション）は Render ごとに変わるので、`visual.json` には入れず、その Render の WAV と並べて置く。

`ProductionSnapshot` 以下の型は `crates/riffra-api/src/output/production.rs` に置き、`Serialize` だけを付ける。TypeScript の利用者はリポジトリ内にいないので `ts-rs` では生成しない。組み立ては `crates/riffra-score/src/production.rs`、包む型と書き込みは今の `visual/mod.rs` に置く。新しい読み取りコマンドは作らない。

### 4.2 形

`production` の中身を示す。

```json
{
  "tracks": [
    {
      "id": "score:track:growl",
      "name": "Growl",
      "kind": "instrument",
      "outputBusId": "score:group:bass",
      "externalAudioSourceTrackIds": [],
      "gainDb": -3.0,
      "pan": 0.0,
      "muted": false,
      "solo": false,
      "controls": [
        {
          "kind": "modWheel",
          "initial": 0.0,
          "interpolation": "step",
          "points": [{ "t": 48.0, "value": 0.1 }]
        },
        {
          "kind": "parameter",
          "parameter": "macro.machine",
          "initial": 0.0,
          "interpolation": "linear",
          "points": []
        }
      ],
      "effects": []
    }
  ],
  "buses": [
    {
      "id": "",
      "name": "",
      "kind": "group",
      "gainDb": 0.0,
      "pan": 0.0,
      "muted": false,
      "solo": false,
      "effects": []
    }
  ],
  "master": {
    "gainDb": -4.2,
    "effects": [
      {
        "id": "score:device:master:effect:glue",
        "name": "Compressor",
        "bypassed": false,
        "source": {
          "type": "native",
          "kind": "compressor",
          "mode": "clean",
          "parameters": [
            {
              "id": "threshold_db",
              "value": -11.0,
              "unit": "db",
              "curve": "linear",
              "minimum": -60.0,
              "maximum": 0.0
            }
          ]
        }
      }
    ]
  },
  "sends": [
    {
      "id": "",
      "trackId": "",
      "returnBusId": "",
      "levelDb": -12.0,
      "position": "postFader",
      "enabled": true
    }
  ],
  "sidechains": [
    {
      "id": "",
      "sourceTrackId": "",
      "targetDeviceId": "",
      "targetOwner": { "kind": "bus", "id": "" },
      "levelDb": 0.0,
      "position": "postFader",
      "enabled": true
    }
  ],
  "automation": [
    {
      "target": { "kind": "trackMix", "trackId": "score:track:sub", "parameter": "volume" },
      "unit": "db",
      "interpolation": "linear",
      "points": [{ "t": 0.0, "value": -6.0 }]
    }
  ],
  "ducking": [
    {
      "sourceTrackId": "score:track:kick",
      "sourceNote": null,
      "targetTrackId": "score:track:sub",
      "dips": [{ "startSec": 48.0, "endSec": 48.21, "depthDb": -10.0 }]
    }
  ]
}
```

`tracks` は、オーディオ Track、Note のない Track、Mute した Track を含めて全部を、並び順のまま出す。外側の `tracks[]` は音符のある Track だけなので、ID で結び付ける。`externalAudioSourceTrackIds` は、他の Track の音を音源の入力に使う配線で、Send にも Sidechain にも現れない。操作だけの Track もここに出る。`Send`・`EffectOwner`・`AutomationTarget`・`InternalParamValue`・`ParameterUnit`・`ParameterCurve` は `riffra-core` の型をそのまま使う。

### 4.3 値の読み方

すべての点列を、読む側が 1 つの規則で評価できるようにする。

- `t` は曲頭からの秒で、丸めない。点は時刻順に並ぶ。
- 時刻 `t` の値は、`t` 以前の最後の点と次の点の間を `interpolation` で結んだ値とする。**同じ時刻に 2 点あるときは後ろが有効**で、段差を表す。
- 最初の点より前は、`controls` では `initial`、`automation` では最初の点の値。最後の点より後は最後の値。

| `interpolation` | 点の間                      | 使うもの                                                           |
| --------------- | --------------------------- | ------------------------------------------------------------------ |
| `step`          | 次の点まで保つ              | `step`、ランプのない操作                                           |
| `linear`        | 値を直線で結ぶ              | `linear`、ランプを含む Parameter                                   |
| `log2`          | `v0 * (v1 / v0)^x`          | 曲線が `Log2` の内蔵エフェクト、`scale` が `log2` の音源 Parameter |
| `amplitude`     | dB を振幅に直して直線で結ぶ | `linearAmplitude`                                                  |

`curve` はエフェクトの Parameter がつまみの位置と物理値をどう対応させるかを表し、点の結び方の `interpolation` とは別の項目にする。`amplitude` は、正準状態の `linearAmplitude`（点の時刻から移り始める）と点の意味が違うので、名前を分ける。

### 4.4 `controls`

- 鳴る演奏と同じ対象に限る。Mute した Track と、音源をバイパスした Track は空にする。
- `kind` は `pitchBend`（-1〜1）、`modWheel`・`aftertouch`（0〜1）、`parameter`（音源の単位の値）、`controlChange`（`number` つき、0〜127）。ペダルは外側の `tracks[].sustain` にある。キースイッチは奏法の選択で連続した値ではないため出さない。内蔵音源の Track では、音に影響しない `controlChange` を出さない。
- 列は種類と、`parameter` / `number` ごとに 1 本。VST3 は MIDI チャンネルごとに分けて `channel` を付け、内蔵音源は音声エンジンと同じくチャンネルを区別しない。
- ランプを含まない列は `step` で、展開済みの点を間引かずに出す。ランプを含む列は `linear`（`scale` が `log2` の Parameter は `log2`）とし、保持と段差は同じ時刻の 2 点で表す。ランプの途中に別の操作が来たら、その時刻の補間値と新しい値の 2 点を置く。
- `initial` は、`pitchBend`・`modWheel`・`aftertouch` が 0、内蔵音源の `parameter` が `sonalloy instrument inspect` の `parameters[].default`。`parameter` の操作がある Track だけ調べる。同じ定義は 1 回だけ調べ、`score_yaml/import.rs` の `inspect_definition` を使う。調べられなければ書き出しを失敗させる。`controlChange` は既定値がプラグイン次第なので `initial` を省く。
- 値は `f32` のまま書く。

`export` は `sonalloy` のパス、内蔵音源のカタログ、データルートを引数に足し、`definition_path` は 3.3 と同じ関数で求める。`sonalloy` の実行は Host の状態のロックを持たずに行い、`project.export-visual` は `project(long)` に変える。

### 4.5 `automation`

- 点のあるレーンをすべて出す。対象の種類は問わない。曲の終端より後の点も、終端までの補間に要るので残す。
- 内蔵エフェクトの値は `InternalParameterSpec::from_normalized` で物理値に直し、`unit` は仕様から決める。レーンの補間が `step` なら `interpolation` も `step` とし、`linear` なら Parameter の `curve` に従って `linear` か `log2` にする。離散値は常に `step` で、値はラベルまたは真偽値。正規化値で直線になるものは、`Linear` なら物理値でも直線、`Log2` なら上の式と一致する。
- VST3 の Parameter は `unit: "normalized"` のまま出す。
- `linearAmplitude` は、点の時刻から `durationSeconds` かけて移る動きを 2 点ずつに展開する。前の移動が終わる前に次の点が来たときの扱いは音声エンジンと同じにする。
- この展開は `dispatcher/automation.rs` の `prepare_lane` にもある。`riffra-core` の `AutomationLane::breakpoints(&self, timebase) -> Vec<(f64, f64)>`（秒と、レーンの単位の値）に移し、両方で使う。`evaluate` は、得た秒をサンプル位置に丸めてから今の `value_at` で評価する。秒の並びは丸めても逆転せず、同じサンプルに重なった点は後ろが有効になるので、音声エンジンとの差は 1 サンプルの移り変わりの中だけに収まる。サンプル範囲を超えたときのエラーは `evaluate` に残す。

点のあるレーンがある対象では、`tracks`・`buses`・`master`・`sends`・`sidechains`・`parameters` にある静的な値は使われず、レーンの値が鳴る。

### 4.6 エフェクトの設定

- 内蔵エフェクトは、カタログの順に全 Parameter を出す。Project に保存されていない Parameter は既定値で補う。`minimum`・`maximum` は数値のものだけ付ける。
- VST3 は `{ "type": "vst3", "scoreParameters": {…} }` とし、リンクした Score の `params` に書かれた値をそのまま入れる。書かれていない、または Score にリンクしていないときは項目ごと省く。Project が持つのは番号順の値だけで名前がないため、Project からは補わない。State とパスは出さない。

### 4.7 `ducking`

- `ducking_lanes` は、有効範囲の選択（出現の指定 → 区間の指定 → 曲全体の優先順）と、1 回ごとの下がり始めと戻り終わりを求めてから、音量の点に直している。前半を `ducking_dips(plan, mix, entries)` に切り出し、下がる tick・戻り終わる予定の tick・深さを返す。`ducking_lanes` はその結果から点を作る。書き出しは同じ結果を使うので、音量の線と規則がずれない。
- `dips` は 1 回の下がりごとの、下がった時刻・戻り終わる時刻・深さとする。戻り切る前に次の下がりが来たら、その時刻で終わる。曲の終端も超えない。この切り詰めは書き出し側で行う。`ducking_lanes` は、途中の値を求めるのに切り詰める前の戻り終わりを使うため。戻る長さを拍で出すと、読む側にテンポの計算が要るため、秒の範囲で出す。
- 1 件は `from` と `to` の組とし、区間ごとに深さが違っても分けない。
- Track は `score_instrument` で探す。`from`・`to` とも、Kit は `kit:<Kit ID>` の Track になる。`from` が Kit の部品のときは、`trigger_note_midi` を Track の `midi.output_note` に通した音高を `sourceNote` に入れ、外側の `notes[].midi` と一致させる。
- Score にリンクしていない Project では `ducking` を省く。リンクしていて設定がなければ空配列にする。
- 関係を示す情報で、実際に鳴る音量は `automation` にある。Project 側で音量を直すと両者は食い違う。

### 4.8 テストと完了の条件

- 4.3 の規則で書いたテスト用の評価関数の結果が、`score inspect --events` の全時刻の値と 0.001 以内（ランプは、始まりの値が実際の値と一致するもの）、`automation evaluate` の 1/16 刻みの値と 0.01 dB（パンと正規化値は 0.001）以内で一致する。対象は、3 種類の補間、`Hz` の内蔵エフェクト、途中で打ち切られるランプ、スウィング、テンポ変更、拍子変更、CC1 と Pitch Bend を含む取り込み MIDI。
- 省略された Parameter が既定値で出る。`automation`・`sidechains`・`ducking` の ID が `tracks`・`buses`・`effects` に必ず存在する。
- 2 回書き出した `visual.json` が同じバイト列になる。既存の `visual_export_writes_the_project_and_is_byte_stable` の Project に、操作・エフェクト・オートメーションを加えて確かめる。
- 書き出しから `production` を除いた残りが、`project.visual-snapshot` の応答と一致する。`dispatcher/project.rs` の既存の比較をこの形に直す。
- `section`・`occurrence` を付けたダッキングの範囲と優先順位、戻り切る前の次の下がり、テンポ変更をまたぐ下がり、Kit を送り先にした場合、リンクのない Project での省略。
- 「ねごと」で、21 Track から Master までの経路と Send 8 本、オートメーション 13 本、ダッキング 3 組、`glue` の `threshold_db: -11`・`ratio: 1.5`・`release_ms: 150` が出る。

---

## 5. 未登録プラグインの `score inspect`

### 5.1 動作

- `score inspect` は、プラグインカタログから選べない VST3（音源・エフェクト）を `diagnostics` に `warning` で載せ、残りを返す。`path`・`line`・`column` は今のエラーと同じ位置を指す。
- 未解決のプラグインも `tracks`・`kits`・`effects`・`instruments` に残す。名前は Score に書かれたプラグイン名、`pluginIdentifier` は Score の `identifier`、`pluginPath` は省く。
- 未解決のプラグインの Parameter を動かすオートメーションは、安定 ID が決まらないため `automation` から除き、同じく `warning` を出す。
- State・Patch・Parameter の誤りは、解決できたプラグインについては今のとおりエラーにする。未解決のプラグインでは調べない。
- `score validate`・`project import-score`・`project rebuild-score` は今のとおり失敗する。

### 5.2 実装

- `resolve_production` と `ReadInput` に `unresolved: UnresolvedPlugins` を足す。`enum UnresolvedPlugins { Reject, Report }` で、`inspect` だけが `Report` を渡す。
- `plugin_source::ResolveError.field` を `enum ResolveField { Plugin, State, Patch }` にし、`Plugin` のときだけ未解決として扱う。
- `ResolvedPlugin` を `{ name: String, entry: Option<PluginEntry>, plugin: Vst3Plugin }` にする。未解決では `entry` が `None`、`plugin.path` は Score のプラグイン名、`disabled_placeholder` は真。Host が開くことはなく、検証だけに使う。
- 未解決のものは、パラメーターの問い合わせ、Sidechain 対応の確認、`production_inputs` の作成を飛ばす。除いたオートメーションの番号は `ScoreDocument.unresolved_automation: BTreeSet<usize>` に持ち、`build_automation` で飛ばす。
- `selected_named_plugin` の文言は、候補が空なら `; candidates: …` を付けない。

### 5.3 テストと完了の条件

- カタログが空の DataRoot で、VST3 の音源・エフェクト・Parameter のオートメーション・Sidechain を含む Score を `inspect` すると、Note・操作・配線が返り、未解決の 1 件ごとに `warning` が出る。同じ Score の `validate` と `import` は失敗する。
- 空の DataRoot で「ねごと」を `inspect --events` すると成功し、OTT が未解決だと分かる。

---

## 6. ドキュメント

永続ドキュメントには、使う人が知るべき契約だけを書く。型やフィールドの書き写し、本書の章立て、経緯は入れない。

| 更新先                                   | 書く内容                                                                                                                                                                                                                                                                                                                                        |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `agents/skills/riffra-headless/SKILL.md` | Capture の説明に、全対象の指定、エフェクト前後の比較のしかた、ゲインリダクションの読み方（何 dB なら効きすぎという目安は書かない）。`export-events` から `sonalloy render events` へつなぐ手順。`export-visual` に `production` の用途と 4.3 の評価規則、`ducking` は関係を示す情報であること。`score inspect` がプラグイン未登録でも読めること |
| `docs/audio-engine.md` 9.2               | Capture の行を、取り出せる位置と Mute の扱い、ゲインリダクションの時刻の基準に直す                                                                                                                                                                                                                                                              |
| `docs/ipc.md` 5.1                        | プロトコル版                                                                                                                                                                                                                                                                                                                                    |
| `docs/score-yaml.md`                     | `score inspect` とプラグイン未登録の関係。`score validate` との違いに触れている箇所だけ                                                                                                                                                                                                                                                         |
| `README.md` の `visual.json` の説明      | 演奏の操作・ミックス・配線を含むこと                                                                                                                                                                                                                                                                                                            |

## 7. 残っていないことの確認

- `1 to 16`、`length(min = 1, max = 16)`、`captures.size() > 16` が検索で 0 件
- `validate_capture_targets`、`omit_stem_section_measurements`、`managed_wav` の旧名が 0 件
- `OfflineStemOutput`、`OfflineRenderTarget::Stems`、C++ の `request.stems`・`plan.stems` が 0 件
- `dispatcher/automation.rs` に `prepare_lane` がなく、`visual/mod.rs` に Clip の展開（`passes`）がない
- `TimelineEngine::OutputCapture` を読むループが 1 か所
- `npm run verify` と `npm run verify:cpp` が通る

## 8. 含めないもの

- Desktop の画面の変更。Capture とイベント書き出しは CLI / MCP で使う
- 波形・スペクトル・音量の時系列を JSON に入れること
- VST3 のゲインリダクション
- 通常再生中のエフェクト前後の採取
- 1 つの命令から Sonalloy を実行すること。書き出しまでを Riffra が担う
