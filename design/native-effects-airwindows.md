# ネイティブエフェクト Airwindows MIT 統合（Clipper / Saturator / Compressor Character / Bitcrusher / Reverb / Chorus）設計書

Riffra のネイティブエフェクト基盤へ **Airwindows（MIT License）の厳選 9 アルゴリズム** を組み込み、全 13 機能名（17 カタログエントリ）のネイティブエフェクト体系を完成させる設計・実装計画書。あわせて既存基盤の潜在バグ（`InternalEffectRegistry` のモード固定、スモークテストの非線形残差判定、`RigNativeParameterEditor` のドラッグ中連続コミット）も修正する。上位方針は [sound-design-effects-map.md](sound-design-effects-map.md)、基盤仕様は [native-effects-foundation.md](native-effects-foundation.md) および [native-effects-standard-dsp.md](native-effects-standard-dsp.md) を正本とする。

---

## 1. 目的と品質基準

聴感チューニングが音質を左右する質感・クリッピング・キャラクター圧縮・空間・コーラスの 9 アルゴリズムを Airwindows（MIT・C++）から直接移植し、FFI なし・物理単位・決定論・GUI モード切替対応で使えるようにする。

既存の品質基準（`f64` 内部計算・32 サンプル固定制御グリッド・44.1〜192 kHz 決定論・`InternalEffectRuntime` 単一 Dry 遅延リング）に加え、Airwindows 移植では以下を必須基準とする：

- **原典忠実と名称隠蔽**：コア DSP 計算は Airwindows 原典（`airwindows/airwindows`, `plugins/LinuxVST/src/<Name>/`）を忠実に移植する。`score.yaml`・正準モデル・GUI には Airwindows 固有名称を露出せず、6 機能名＋モード（`clipper`・`saturator(tape|drive|wavefold)`・`compressor(character)`・`bitcrusher`・`reverb(plate|ambient)`・`chorus`）に統一する。
- **ヘッドルーム原則との両立**：上位方針「意図的なクリップは `clipper` と `meta.master` のみ」に従い、`saturator(tape)`（`ToTape8`）および `compressor(character)`（`Pressure5`）からは末尾の安全クリッパー（ClipOnly2）を外して float ヘッドルームを保つ（両者のレイテンシも `0` となる）。
- **無音厳密ゼロと決定論**：原典先頭の旧式デノーマル乱数注入（`fabs(x) < 1.18e-23` 時の `fpd` 加算）および末尾の 32-bit float TPDF ディザ（`frexpf` + `fpd` 加算）は取り除き、Riffra の `juce::ScopedNoDenormals` と `flushDenormal` で代替する。音楽的コアで乱数を使う 2 種（`ToTape8` のフラッター、`Galactic3` のビブラートドリフト）は固定シードの決定論 PRNG（`DeterministicRng`）を使い、`reset()` で初期シードへ戻す。
- **ブロックサイズ非依存性**：原典で `inFramesToProcess` に依存する **`Fracture2`** と **`DeRez3`** を含め、全 9 アルゴリズムを 32 サンプル固定制御グリッド（`kControlGridSamples`）上で駆動し、`blockSize = 64 / 441 / 512` の出力を一致させる。
- **固定整数レイテンシの実遅延一致**：`clipper`（`ADClip8`）の ClipOnly2 は原典どおり 1 段 1 サンプル遅延（サンプルレート非依存）とし、全モード固定 `latencySamples() = 6` を申告する。純粋遅延でレイテンシが生じるエフェクト（`clipper`・`filter`）の単体テストで、44.1〜192 kHz における実遅延と `latencySamples()` の一致を検証する。
- **MIT ライセンス表記**：リポジトリルートに `THIRD_PARTY_NOTICES.md` を新設し、Airwindows（Copyright (c) 2018 Chris Johnson, MIT License）全文と対象 9 アルゴリズムを記載する。各移植ソースファイル先頭にも MIT ライセンスヘッダを保持し、配布バイナリ／パッケージにも `THIRD_PARTY_NOTICES.md` を同梱する。

---

## 2. モード一般化・共通基盤・既存バグ修正

### 2.1 モード付き `InternalEffectType` と単位の拡張（Rust / C++ / Contract）

#### Rust（`crates/riffra-core/src/domain/plugin/internal.rs`）

```rust
pub enum InternalEffectType {
    Eq,
    Compressor(CompressorMode),
    Utility,
    TransientShaper,
    Filter,
    Delay,
    Phaser,
    Flanger,
    Clipper,
    Saturator(SaturatorMode),
    Bitcrusher,
    Reverb(ReverbMode),
    Chorus,
}

pub enum CompressorMode { Clean, Character }
pub enum SaturatorMode  { Tape, Drive, Wavefold }
pub enum ReverbMode     { Plate, Ambient }
```

- `ParameterUnit` に `Bits`（表示単位 `"bit"`、スペースあり、C++ `ParameterUnit::bits`）を追加する（`bitcrusher` の `bits` 用）。
- `supports_sidechain` は `Compressor(Clean)` のみ `true`、`Compressor(Character)` は原典 `Pressure5` の検出と前後フィルタが密結合しているため `false` とする。
- `InternalEffectRuntime::reportsGainReduction()` は既存の `kind == compressor` 判定を維持する（`Compressor(Clean)`・`Compressor(Character)` 双方で GR メーターを出力）。
- `InternalEffectType::from_kind_and_mode` はカタログ順の先頭エントリを各 kind の既定モード（`compressor` → `clean`、`saturator` → `tape`、`reverb` → `plate`）として解決する。
- `DOCUMENT_SCHEMA_VERSION` は `5`、`kMaximumInternalParameters` は `32` のまま維持する（新規 9 種の最大パラメータ数は `saturator(tape)` / `reverb(ambient)` の 10）。

#### C++（`InternalEffectCatalog.h` / `ExecutionGraph.h` / `ExecutionGraphDecoder.cpp` / `InternalEffectRegistry.cpp`）

- 現行の `CompressorMode` 単独フィールドを、単一の **`InternalEffectMode`**（`none, clean, character, tape, drive, wavefold, plate, ambient`）および契約側の **`InternalEffectModeSpec`** へ置き換える。
- 生成ヘッダ `InternalEffectCatalog.h` の `InternalEffectSpec` に `std::string_view identifier;`（例：`"compressor:character"`, `"saturator:tape"`, `"reverb:ambient"`）を出力し、テスト表示名（`effectName`）等の単一正本とする。なお `contract/ExecutionGraph.h` から `effects/` への循環インクルードを避けるため、`effectDeviceDiagnosticPath` は `InternalEffectTypeSpec` の `(kind, mode)` から直接 `"internal:<kind>"` / `"internal:<kind>:<mode>"` を組み立てる。
- `ExecutionGraphDecoder.cpp` はモード付き 3 種（`compressor` / `saturator` / `reverb`）で `mode` フィールドを必須デコードし、他 10 種では `mode` なしを検証する。
- `InternalEffectRegistry.cpp` の `catalogType()` が `type.mode` を正しく写像し、`createProcessor()` が `(kind, mode)` のペアで分岐するように修正する（これにより `InternalEffectRuntime::matches()` と `PluginChain` のモード単体差替が正しく動作する）。

### 2.2 Airwindows 共通基盤（`native/audio-engine/src/effects/airwindows/AirwindowsCommon.h`）

9 アルゴリズム間の重複実装を防ぐため、以下を `AirwindowsCommon.h` に集約し第 1 段階で確定させる：

1. **`DeterministicRng`**：
   - xorshift32（`state ^= state << 13; state ^= state >> 17; state ^= state << 5;`）。固定初期シード（L: `0x5EED1234U`、R: `0x5EED5678U`）を持ち、`reset()` で初期シードへ戻す。`advance(int steps)` で `steps` 回進める。
2. **`AdClipOnly2Stage`**（`ADClip8` 用 1 サンプル遅延ステージ）：
   - 原典 `ADClip8` の 1.618 スケール定数（閾値 `1.618033988749894`、係数 `0.381966011250105` / `0.618033988749894`）とスルー制限・ClipOnly2 を実装。
   - 原典のループ上書き挙動どおり実遅延は **常に 1 サンプル**（`spacing` 配列は持たない）。`lastSampleLeft()` / `lastSampleRight()` の参照口と `reset()` を提供する。
3. **`ReverbWrapper`**（`reverb(plate)`・`reverb(ambient)` 共通ラッパー）：
   - パラメータインデックス差異を吸収するため、物理値構造体で制御する：
     ```cpp
     struct ReverbWrapperParams final {
         double preDelayMs = 0.0;
         double hpHz = 120.0;
         double lpHz = 8000.0;
         double mixPercent = 25.0;
         double outputDb = 0.0;
     };
     struct ReverbWrapperImmediate final {
         bool preDelay = false, hp = false, lp = false, mix = false, output = false;
     };
     ```
   - `prepare(double sampleRate)`：最大 `250 ms` のステレオ `FractionalDelayLine`（Pre-Delay、`pre_delay_ms` は $\tau = 20\text{ ms}$ 平滑）、後段 Wet 経路の `f64` 12 dB/oct ZDF-SVF HPF/LPF、`mix` スムーザー、`OutputTrim` を初期化。
   - `setTargets(const ReverbWrapperParams&, const ReverbWrapperImmediate&)`・`beginSegment(int samples)`。
   - `template <typename TankFn> void process(const InternalEffectBlock& block, TankFn&& processTankSample)`: 制御グリッド上で Pre-Delay → `processTankSample(inL, inR, wetL, wetR)` → 後段 Wet HPF/LPF → `block.delayedDry` との `mix` ブレンド → `OutputTrim` を実行する。
   - `hasPendingActivity(bool tankHasActivity)`：`preDelayLine.hasPendingActivity() || tankHasActivity || lastWetPeak > 1e-6` を返す。
   - `reset()` / `advanceSilence(int numSamples)`：Pre-Delay・SVF 状態をクリアし、スムーザーを前進させる。

### 2.3 既存スモークテスト・UI のバグ修正

- **`InternalEffectSmokeTest` のクリック判定**：
  - `SmoothsAnAudibleParameterChange` は、1 本の出力から変更前の定常区間・遷移区間（変更から100 ms）・変更後の定常区間を取り、各区間の 4 kHz 以上残差ピークを測る。遷移区間のピークが `-40 dBFS` と変更前後の定常区間の大きい方に 1 dB を足した値のうち大きい方を超えないことでスムージングを検証する。比較対象は同じ出力とその内部状態の履歴であり、非線形エフェクト自身の高調波に誤反応せず、遷移で余計に増えた高域だけを検出する。
  - `CrossfadesBypassTogglesToDryAndBack` は、定常 Wet 出力と遅延 Dry をランタイムと同じ `Crossfade` 軌跡で合成した理想遷移との差分の高域残差ピーク（`< -40 dBFS`）で判定する。
  - `audibleChange` は `(kind, mode)` で分岐し、各エントリの中核パラメータを切り替える。ただし `bitcrusher` は `output_db` とする（`bits`・`rate_hz` の瞬時切替は量子化グリッドを動かすだけで、段差が出力自身の量子化ノイズを超えず、クリックになり得ないため）。
- **`RigNativeParameterEditor.tsx` のドラッグ中連続コミット修正（第 2 段階 レーン C）**：
  - スライダー `onChange` ごとに `rig.effect.native.set` を発行している現状を改め、ドラッグ中はローカルドラフト状態のみ更新し、ポインタ解放時に 1 回だけ `rig.effect.native.set` でコミットする形へ修正する（`effect.native.preview` は `EffectOwner` 専用であり Rig 側プレビュー命令は未設のため、まずは連発コミット抑止に絞る）。

---

## 3. 9 アルゴリズムの詳細仕様（原典マッピング・物理単位・`advanceSilence`）

すべてのエフェクトはステレオ（2 ch）・44.1 kHz〜192 kHz 対応とし、連続パラメータの手動変更スムージングは $\tau = 5\text{ ms}$（`pre_delay_ms` は $\tau = 20\text{ ms}$）、`mix`（Dry/Wet 線形クロスフェード）と `output_db` を標準装備する。

### 3.1 `clipper`（`#4` — Airwindows `ADClip8`）

- **原典コア**：`ADClip8`（最大 6 段カスケード・スルーリミッタ＋`AdClipOnly2Stage`）。
- **天井変換**：原典は入力を `× 1.618033988749894` して処理するため、出力乗数は **`ceiling = decibelsToGain(ceiling_db) / 1.618033988749894`** とする（`ceiling_db = 0.0` で 0 dBFS、`-0.5` で `-0.5 dBFS`）。
- **固定レイテンシ（6 サンプル）**：`latencySamples() = 6` 固定。`stageSetting`（1〜6 段）処理後に `6 - stageSetting` サンプルをステレオ遅延リングでパディングする。`clip_only`（mode 3）は stage 0 の前で算出される遅延 0 の整流差分 `overshoot`（直流成分を含む）のため、**全 6 サンプル**をパディングして厳密に 6 サンプルへ揃える。`clip_mode` 切替時は 15 ms クロスフェード中のみ旧モードと新モードの 2 系統の状態を並走させて出力をブレンドする。
- **レイテンシ / テール / `advanceSilence`**：`6` samples / `0` samples / 全ステージとパディングリングをクリアしスムーザー前進。

| index | id           | 単位     | 範囲                                                                                             | 既定値     | カーブ   | automatable | 原典対応                                                   |
| ----: | ------------ | -------- | ------------------------------------------------------------------------------------------------ | ---------- | -------- | ----------- | ---------------------------------------------------------- |
|     0 | `boost_db`   | Db       | `0.0..18.0`                                                                                      | `0.0`      | Linear   | `true`      | `inputGain = decibelsToGain(boost_db)`                     |
|     1 | `ceiling_db` | Db       | `-12.0..0.0`                                                                                     | `-0.5`     | Linear   | `true`      | `ceiling = decibelsToGain(ceiling_db) / 1.618033988749894` |
|     2 | `clip_mode`  | Discrete | `["normal","gain_matched","clip_only","afterburner","explode","nuke","apocalypse","apotheosis"]` | `"normal"` | Discrete | `false`     | `mode = 1..8`                                              |
|     3 | `mix`        | Percent  | `0.0..100.0`                                                                                     | `100.0`    | Linear   | `true`      | `block.delayedDry` との Dry/Wet                            |
|     4 | `output_db`  | Db       | `-24.0..24.0`                                                                                    | `0.0`      | Linear   | `true`      | 最終出力トリム                                             |

---

### 3.2 `saturator`（`mode: tape` — `#6` — Airwindows `ToTape8`）

- **原典コア**：`ToTape8`（Dubly 傾き・シェイプ、フラッター、バイアス・スルー制限、ヘッドバンプ）。末尾の ClipOnly2 は外し float ヘッドルームを保つ。
- **パラメータと注意点**：`inputGain = decibelsToGain(drive_db)`、`H = sqrt((head_bump_hz - 25.0) / 175.0)`、`F = (bias + 100.0) / 200.0`、`head_bump` 既定値は原典どおり `50.0%`、`flutter` 既定値は `0.0%`（`flutter > 0` では原典の可変遅延により `mix < 100%` でコーラス的コムが生じる仕様）。原典 `Output I` はユニティ固定（`0.5`）とし `output_db` で制御する。
- **レイテンシ / テール / `advanceSilence`**：`0` samples / `ceil(0.1 * sampleRate)` samples / 信号状態・フラッターバッファをクリアし、スムーザー前進および `flutter > 0` 時の `sweepL/R`・`DeterministicRng` の原典 1 サンプル更新式を `n` 回実行（オフライン一致）。

| index | id              | 単位    | 範囲            | 既定値  | カーブ | automatable | 原典対応                               |
| ----: | --------------- | ------- | --------------- | ------- | ------ | ----------- | -------------------------------------- |
|     0 | `drive_db`      | Db      | `-12.0..12.0`   | `0.0`   | Linear | `true`      | `inputGain = decibelsToGain(drive_db)` |
|     1 | `tilt`          | Percent | `0.0..100.0`    | `50.0`  | Linear | `true`      | `B`（Dubly Tilt）                      |
|     2 | `shape`         | Percent | `0.0..100.0`    | `50.0`  | Linear | `true`      | `C`（Dubly Shape）                     |
|     3 | `flutter`       | Percent | `0.0..100.0`    | `0.0`   | Linear | `true`      | `D`（Flutter Depth）                   |
|     4 | `flutter_speed` | Percent | `0.0..100.0`    | `50.0`  | Linear | `true`      | `E`（Flutter Speed）                   |
|     5 | `bias`          | Percent | `-100.0..100.0` | `0.0`   | Linear | `true`      | `F = (bias + 100) / 200`               |
|     6 | `head_bump`     | Percent | `0.0..100.0`    | `50.0`  | Linear | `true`      | `G`（Head Bump Amount）                |
|     7 | `head_bump_hz`  | Hz      | `25.0..200.0`   | `68.75` | Log2   | `true`      | `H = sqrt((hz - 25) / 175)`            |
|     8 | `mix`           | Percent | `0.0..100.0`    | `100.0` | Linear | `true`      | パラレル Dry/Wet                       |
|     9 | `output_db`     | Db      | `-24.0..24.0`   | `0.0`   | Linear | `true`      | 最終出力トリム                         |

---

### 3.3 `saturator`（`mode: drive` — `#6` — Airwindows `PurestDrive`）

- **原典コア**：`PurestDrive`（サイン波ベース飽和＋サンプル間ダイナミックブレンド）。入力レベル依存の特性を活かすため、必要に応じて前段 `eq` / `utility` でゲイン調整する。
- **レイテンシ / テール / `advanceSilence`**：`0` samples / `0` samples / `previousSampleL/R` をクリアしスムーザー前進。

| index | id          | 単位    | 範囲          | 既定値  | カーブ | automatable | 原典対応         |
| ----: | ----------- | ------- | ------------- | ------- | ------ | ----------- | ---------------- |
|     0 | `drive`     | Percent | `0.0..100.0`  | `30.0`  | Linear | `true`      | `A`（Drive）     |
|     1 | `mix`       | Percent | `0.0..100.0`  | `100.0` | Linear | `true`      | パラレル Dry/Wet |
|     2 | `output_db` | Db      | `-24.0..24.0` | `0.0`   | Linear | `true`      | 最終出力トリム   |

---

### 3.4 `saturator`（`mode: wavefold` — `#10` — Airwindows `Fracture2`）

- **原典コア**：`Fracture2`（多段ウェーブフォルダー）。原典の `inFramesToProcess` 補間を 32 サンプル固定制御グリッド上の `SegmentRamp` へ置き換え、ブロックサイズ非依存にする。
- **物理単位化と数値安全**：
  - `drive_db`（`0.0..20.0 dB`, 既定 `0.0 dB`）→ `density = decibelsToGain(drive_db)`（原典の `1.0x..10.0x` と同一範囲、0% 無音バグを排除）。
  - `stages`（Discrete `["0","1","2","3","4","5","6","7","8"]`, `choice_values: [0..8]`, 既定 `"0"`, `automatable: false`, 切替時は 15 ms クロスフェード）→ 原典の整数折り返し段数 `int(B * 8)`。
  - 各折り返し段の `x * (|x| + 1)` の前に `std::clamp(x, -1.0e6, 1.0e6)` を入れ、`sin(inf) = NaN` による暴走リセットを完全に防ぐ。
  - 原典 `Output D` はユニティ固定とし `output_db` で制御する。
- **レイテンシ / テール / `advanceSilence`**：`0` samples / `0` samples / 状態クリアしスムーザー前進。

| index | id          | 単位     | 範囲                                    | 既定値  | カーブ   | automatable | 原典対応                             |
| ----: | ----------- | -------- | --------------------------------------- | ------- | -------- | ----------- | ------------------------------------ |
|     0 | `drive_db`  | Db       | `0.0..20.0`                             | `0.0`   | Linear   | `true`      | `density = decibelsToGain(drive_db)` |
|     1 | `stages`    | Discrete | `["0","1","2","3","4","5","6","7","8"]` | `"0"`   | Discrete | `false`     | 折り返し段数（15 ms クロスフェード） |
|     2 | `threshold` | Percent  | `0.0..100.0`                            | `50.0`  | Linear   | `true`      | `C`（Threshold）                     |
|     3 | `mix`       | Percent  | `0.0..100.0`                            | `100.0` | Linear   | `true`      | `E`（Dry/Wet）                       |
|     4 | `output_db` | Db       | `-24.0..24.0`                           | `0.0`   | Linear   | `true`      | 最終出力トリム                       |

---

### 3.5 `compressor`（`mode: character` — `#7` — Airwindows `Pressure5`）

- **原典コア**：`Pressure5`（ステレオリンク Vari-Mu 圧縮・Mewiness・Paw/Claw スルー感応・超音波 Biquad）。末尾の ClipOnly2 は外して float ヘッドルームを保ち、`slewMax` 計算用の 1 サンプル前値 `lastSampleL/R` を独立保持する。
- **GR メータリング**：原典で L/R 共通に掛ける `coefficient` から毎サンプル `grDb = (coefficient < 1.0) ? std::max(-60.0, 20.0 * std::log10(std::max(coefficient, 1e-6))) : 0.0` を集計し、`consumeGainReduction()` で `grDbPeak` / `grDbAvg` を公開する。
- **パラメータ変換**：`D = (paw_claw + 100.0) / 200.0`、原典 `Output E` はユニティ固定（`0.5`）とし `output_db` で制御する。
- **レイテンシ / テール / `advanceSilence`**：`0` samples / `0` samples / Biquad・`lastSampleL/R` をクリアしスムーザー前進、さらに無音時のスカラー漸化式（`muSpeedA/B → fastest`、`muCoefficientA/B → 1.0`）を `n` サンプル回し `flip` を `n & 1` で反転させる（オフライン厳密一致）。

| index | id          | 単位    | 範囲            | 既定値  | カーブ | automatable | 原典対応                     |
| ----: | ----------- | ------- | --------------- | ------- | ------ | ----------- | ---------------------------- |
|     0 | `pressure`  | Percent | `0.0..100.0`    | `35.0`  | Linear | `true`      | `A`（Pressure）              |
|     1 | `speed`     | Percent | `0.0..100.0`    | `25.0`  | Linear | `true`      | `B`（Speed）                 |
|     2 | `mewiness`  | Percent | `0.0..100.0`    | `100.0` | Linear | `true`      | `C`（Mewiness）              |
|     3 | `paw_claw`  | Percent | `-100.0..100.0` | `0.0`   | Linear | `true`      | `D = (paw_claw + 100) / 200` |
|     4 | `mix`       | Percent | `0.0..100.0`    | `100.0` | Linear | `true`      | `F`（Dry/Wet）               |
|     5 | `output_db` | Db      | `-24.0..24.0`   | `0.0`   | Linear | `true`      | 最終出力トリム               |

---

### 3.6 `bitcrusher`（`#10` — Airwindows `DeRez3`）

- **原典コア**：`DeRez3`（ベジェ補間サンプルレート低減＋ビット低減）。原典の `inFramesToProcess` 補間を 32 サンプル固定制御グリッド上の `SegmentRamp` へ置き換え、ブロックサイズ非依存にする。
- **物理単位化と Dry/Wet 統一**：
  - `rate_hz`（`50.0..44100.0 Hz`, `Log2`, 既定 `44100.0`）→ 原典 `A = std::cbrt(rate_hz / 44100.0)`（44.1 kHz 時 `rate_hz = 44100` は原典の 2 点平均フィルタ特性となり、48 kHz 以上では原典どおり 44.1 kHz 相当への再標本化によるわずかな音色変化が生じる仕様）。
  - `bits`（`1.0..16.0 bit`, `Linear`, 既定 `16.0`）→ 原典 `B = (bits - 1.0) / 15.0`。
  - 原典の独自 `C`（0.5 で Dry+Wet 最大）は使わず、コア出力を 100% Wet として Riffra 標準の `mix`（Dry/Wet 線形クロスフェード）で合成する。
- **レイテンシ / テール / `advanceSilence`**：`0` samples / `0` samples / 信号状態クリア＋スムーザー前進＋原典の `bez_cycle` 1 サンプル更新式（`bez_cycle += derez; if (bez_cycle > 1.0) bez_cycle -= 1.0;`）を `n` 回実行（オフライン厳密一致）。

| index | id          | 単位    | 範囲            | 既定値    | カーブ | automatable | 原典対応                    |
| ----: | ----------- | ------- | --------------- | --------- | ------ | ----------- | --------------------------- |
|     0 | `rate_hz`   | Hz      | `50.0..44100.0` | `44100.0` | Log2   | `true`      | `A = cbrt(rate_hz / 44100)` |
|     1 | `bits`      | Bits    | `1.0..16.0`     | `16.0`    | Linear | `true`      | `B = (bits - 1) / 15`       |
|     2 | `mix`       | Percent | `0.0..100.0`    | `100.0`   | Linear | `true`      | 標準 Dry/Wet                |
|     3 | `output_db` | Db      | `-24.0..24.0`   | `0.0`     | Linear | `true`      | 最終出力トリム              |

---

### 3.7 `reverb`（`mode: plate` — `#11` — Airwindows `kPlateA` + `ReverbWrapper`）

- **原典コア**：`kPlateA`（Householder 行列プレートリバーブ、`cycleEnd = clamp(floor(overallscale), 1, 4)` により 44.1〜192 kHz すべて安全動作）。
- **パラメータ整理とラッパー統合**：
  - 原典 `B` は帰還量（残響長）を制御するため、パラメータ名は **`decay`** とする。
  - 原典 `InputPad A = 1.0`、`Low Cut C = 1.0`（原典既定値：約 54 Hz の 1 次 HPF 2 段で固定、追加の帯域整理はラッパーの `hp_hz` で行う）、`Predelay D = 0.0`、`Wetness E = 1.0` へ固定し、Pre-Delay・後段 Wet HPF/LPF・Dry/Wet・Output Trim を共通 `ReverbWrapper` で処理する。
- **レイテンシ / テール / 休止保護 / `advanceSilence`**：`0` samples / 固定 `ceil(2.0 * sampleRate)` samples / 配列全走査を避け、`-120 dBFS` 超の値をタンクへ最後に書き込んだ回数と最大遅延長を比較する $O(1)$ 判定を `ReverbWrapper::hasPendingActivity()` へ渡す / タンク・ラッパー全クリア＋スムーザー前進＋原典の `cycle` 1 サンプル更新式を `n` 回実行。

| index | id             | 単位    | 範囲             | 既定値   | カーブ | automatable | 原典／ラッパー対応     |
| ----: | -------------- | ------- | ---------------- | -------- | ------ | ----------- | ---------------------- |
|     0 | `pre_delay_ms` | Ms      | `0.0..250.0`     | `15.0`   | Linear | `true`      | ラッパー前段 Pre-Delay |
|     1 | `decay`        | Percent | `0.0..100.0`     | `50.0`   | Linear | `true`      | `B`（Regen / Decay）   |
|     2 | `hp_hz`        | Hz      | `20.0..2000.0`   | `120.0`  | Log2   | `true`      | ラッパー後段 Wet HPF   |
|     3 | `lp_hz`        | Hz      | `500.0..20000.0` | `8000.0` | Log2   | `true`      | ラッパー後段 Wet LPF   |
|     4 | `mix`          | Percent | `0.0..100.0`     | `25.0`   | Linear | `true`      | ラッパー Dry/Wet       |
|     5 | `output_db`    | Db      | `-24.0..24.0`    | `0.0`    | Linear | `true`      | 最終出力トリム         |

---

### 3.8 `reverb`（`mode: ambient` — `#12` — Airwindows `Galactic3` + `ReverbWrapper`）

- **原典コア**：`Galactic3`（ベジェ・アンダーサンプリング付き大型アンビエントリバーブ）。
  - ビブラート速度 `vibM` とビブラートディレイ長（256 サンプル @ 44.1 kHz）を `overallscale` でサンプルレート換算し、`prepare(sampleRate)` でバッファサイズを動的確保する。
  - ビブラートドリフトの `oldfpd` 更新には `DeterministicRng` を使用する。
  - `replace = 0%` は帰還 1.0・入力 0 のフリーズ動作となる仕様。
- **ラッパー統合**：原典 `Dry/Wet F = 1.0` 固定とし、Pre-Delay・後段 Wet HPF/LPF・Dry/Wet・Output Trim を `ReverbWrapper` で処理する。
- **レイテンシ / テール / 休止保護 / `advanceSilence`**：`0` samples / 固定 `ceil(2.0 * sampleRate)` samples / アンダーサンプリング後のタンク書き込み回数ベースで「`-120 dBFS` 超を最後に書き込んだ時刻と最大遅延長」を比較する $O(1)$ 判定（極低 `derez` の長遅延にも対応）を `ReverbWrapper::hasPendingActivity()` へ渡す / タンク・ラッパー全クリア＋スムーザー前進＋原典の `bez_cycle`・`vibM`・`DeterministicRng` の 1 サンプル更新式を `n` 回実行。

| index | id             | 単位    | 範囲             | 既定値   | カーブ | automatable | 原典／ラッパー対応              |
| ----: | -------------- | ------- | ---------------- | -------- | ------ | ----------- | ------------------------------- |
|     0 | `pre_delay_ms` | Ms      | `0.0..250.0`     | `20.0`   | Linear | `true`      | ラッパー前段 Pre-Delay          |
|     1 | `replace`      | Percent | `0.0..100.0`     | `50.0`   | Linear | `true`      | `A`（Replace、`0%` = フリーズ） |
|     2 | `brightness`   | Percent | `0.0..100.0`     | `50.0`   | Linear | `true`      | `B`（Brightness）               |
|     3 | `detune`       | Percent | `0.0..100.0`     | `50.0`   | Linear | `true`      | `C`（Detune）                   |
|     4 | `derez`        | Percent | `0.0..100.0`     | `100.0`  | Linear | `true`      | `D`（Derez）                    |
|     5 | `bigness`      | Percent | `0.0..100.0`     | `80.0`   | Linear | `true`      | `E`（Bigness）                  |
|     6 | `hp_hz`        | Hz      | `20.0..2000.0`   | `120.0`  | Log2   | `true`      | ラッパー後段 Wet HPF            |
|     7 | `lp_hz`        | Hz      | `500.0..20000.0` | `8000.0` | Log2   | `true`      | ラッパー後段 Wet LPF            |
|     8 | `mix`          | Percent | `0.0..100.0`     | `30.0`   | Linear | `true`      | ラッパー Dry/Wet                |
|     9 | `output_db`    | Db      | `-24.0..24.0`    | `0.0`    | Linear | `true`      | 最終出力トリム                  |

---

### 3.9 `chorus`（`#14` — Airwindows `ChorusEnsemble`）

- **原典コア**：`ChorusEnsemble`（4 タップ変調コーラス・アンサンブル）。
- **サンプルレート補正と物理単位化**：
  - 原典の `speed *= overallscale` の誤りを修正し、物理単位 **`rate_hz`**（`0.05..5.0 Hz`, `Log2`, 既定 `0.4`）からラジアン増分 `2 * pi * rate_hz / sampleRate` で駆動する。
  - 物理単位 **`depth_ms`**（`0.5..15.0 ms`, `Log2`, 既定 `3.5`）から `range = depth_ms * 0.001 * sampleRate` とし、`prepare(sampleRate)` で `loopLimit = ceil(0.08 * sampleRate)` 以上の遅延バッファ（`2 * loopLimit + 16`）を動的確保して 44.1〜192 kHz すべてで同一の物理変調深さと境界安全性を保つ。
  - 原典 `C` が変調深さと air 補正へ結合している点を分離し、コア内部の変調・air 係数は固定（1.0）として Riffra 標準の `mix`（`0..100%`）で Dry/Wet 合成する。
- **レイテンシ / テール / `advanceSilence`**：`0` samples / `ceil(0.2 * sampleRate)` samples / 遅延バッファ・air 状態クリア＋スムーザー前進＋原典の `sweep` 1 サンプル更新式を `n` 回実行。

| index | id          | 単位    | 範囲          | 既定値 | カーブ | automatable | 原典対応       |
| ----: | ----------- | ------- | ------------- | ------ | ------ | ----------- | -------------- |
|     0 | `rate_hz`   | Hz      | `0.05..5.0`   | `0.4`  | Log2   | `true`      | LFO 速度（Hz） |
|     1 | `depth_ms`  | Ms      | `0.5..15.0`   | `3.5`  | Log2   | `true`      | 変調深さ（ms） |
|     2 | `mix`       | Percent | `0.0..100.0`  | `50.0` | Linear | `true`      | 標準 Dry/Wet   |
|     3 | `output_db` | Db      | `-24.0..24.0` | `0.0`  | Linear | `true`      | 最終出力トリム |

---

## 4. Score YAML・CLI・画面（`apps/desktop`）

### 4.1 Score YAML 記法例

```yaml
effects:
  - id: drum-clip
    native:
      type: clipper
      params:
        boost_db: 4.5
        ceiling_db: -0.3
        clip_mode: normal
  - id: bus-tape
    native:
      type: saturator
      mode: tape
      params:
        drive_db: 3.0
        head_bump: 50
        head_bump_hz: 60
  - id: drum-glue
    native:
      type: compressor
      mode: character
      params:
        pressure: 45
        speed: 35
        paw_claw: 20
        mix: 75
  - id: vocal-plate
    native:
      type: reverb
      mode: plate
      params:
        pre_delay_ms: 25
        decay: 45
        hp_hz: 180
        lp_hz: 7000
        mix: 100
```

- モード付き 3 種（`compressor` / `saturator` / `reverb`）で `mode` を省略した場合は既定モード（`clean` / `tape` / `plate`）が選ばれる。`score_yaml/export` ではモード付き 3 種に常に `mode` を明示出力する。

### 4.2 画面（`apps/desktop`）

- `npm run gen:types` で `SaturatorMode`・`ReverbMode`・拡張 `CompressorMode`・`ParameterUnit`（`bits`）・`InternalEffectType` を生成する。
- `apps/desktop/src/model/native-effects.ts` に全 13 機能名（`NATIVE_EFFECTS`）と、モード付き 3 種ごとのモード一覧（`NATIVE_EFFECT_MODES`：`compressor` = `clean`/`character`、`saturator` = `tape`/`drive`/`wavefold`、`reverb` = `plate`/`ambient`）を定義する。
- `apps/desktop/src/native/api/devices.ts` の `setNativeEffectParams` に `effectType?: InternalEffectType` を追加し、`DevicesPanel.tsx` から `effectType` を `NativeEffectParameterEditor.tsx` へ渡す。
- `NativeEffectParameterEditor.tsx` および `RigNativeParameterEditor.tsx` のヘッダにモード切替 `<select>` を追加し、変更時は `effect.native.set` / `rig.effect.native.set`（`effectType` 指定・空 `params`）を 1 コミットで発行する（再生中のオートメーション Read アクティブ時は無効化）。新モードと不整合なオートメーションレーンまたはサイドチェイン送りが存在してバックエンドが検証エラーを返した場合は、無断削除せずエラーメッセージを `InlineMessage`（`onError`）へそのまま表示する。
- `RigNativeParameterEditor.tsx` のスライダー操作をドラッグ中はローカルドラフト状態のみ更新し、ポインタ解放時に 1 回だけ `rig.effect.native.set` を発行する形へ修正する。

---

## 5. テスト

### 5.1 C++ 共通スモークテスト（全 17 カタログエントリ自動適用）

`InternalEffectSmokeTest` で全 17 エントリに対し、数値安全・NaN 復旧・無音厳密ゼロ／DC 非蓄積・リセット決定論（`ToTape8` / `Galactic3` の `DeterministicRng` 含む）・ブロックサイズ非依存（64 / 441 / 512、`Fracture2` / `DeRez3` 含む）・遷移区間と前後の定常区間の高域残差の比較によるスムージング判定と理想遷移参照との差分によるバイパスクロスフェード判定・44.1〜192 kHz 耐性を自動検証する。

### 5.2 C++ 新規 9 単体テスト（`native/audio-engine/tests/effects/`）

- **`ClipperProcessorTest`**：`boost_db = 12`・`ceiling_db = -1.0` で出力ピーク `<= decibelsToGain(-1.0) + 0.02`、全 8 `clip_mode` および 44.1〜192 kHz で `latencySamples() == 6` およびインパルス実遅延 == 6、`clip_only` が過大入力の整流差分（直流成分あり）を 6 サンプル遅延で出力すること、`mix = 0%` で遅延 Dry 一致、`clip_mode` 切替時のクリック不在。
- **`TapeSaturatorProcessorTest`**：`drive_db = 6` で倍音生成、`head_bump` で低域ブースト、`flutter > 0` でリセット決定論一致および `advanceSilence` 後一致、`latencySamples() == 0`、`drive_db = 0`・`+6 dBFS` 入力で出力ピーク `> 0.955`（ClipOnly2 天井でハードクリップされないこと）。
- **`DriveSaturatorProcessorTest`**：`drive = 0%` でクリーンパススルー、`drive = 80%` で奇数次倍音付加、`mix = 0%` パススルー。
- **`WavefoldSaturatorProcessorTest`**：`drive_db` / `stages` 増加で高次倍音増加、極大入力＋`stages = 8` で NaN にならないこと、ブロックサイズ 64 vs 512 一致、`stages` 切替時のクリック不在。
- **`CharacterCompressorProcessorTest`**：大信号入力でレベル圧縮かつ `consumeGainReduction()` が負の `peakDb` / `averageDb` を返すこと、`paw_claw` 変更でトランジェント応答が変わること、`latencySamples() == 0`、`advanceSilence` がオフライン無音処理と一致すること。
- **`BitcrusherProcessorTest`**：`mix = 0%` で原音一致、`rate_hz = 2000` / `bits = 4` で明確なエイリアシング・量子化歪み発生、ブロックサイズ 64 vs 512 一致、`advanceSilence` 後の一致。
- **`PlateReverbProcessorTest`**：インパルス入力で `pre_delay_ms = 50` の到達遅延確認、後段 `hp_hz` / `lp_hz` による Wet 帯域変化、`decay` 増加でテール長増加、`hasPendingActivity()` が残響中 `true` → 減衰後 `false`。
- **`AmbientReverbProcessorTest`**：`pre_delay_ms`・`hp_hz` / `lp_hz` 動作、`bigness` / `replace` で残響長変化、`replace = 0%` のフリーズ維持、`detune > 0` でリセット決定論一致、極低 `derez` でもタンク内信号で `hasPendingActivity() == true` を維持すること。
- **`ChorusProcessorTest`**：`rate_hz` / `depth_ms` が 48 kHz と 192 kHz で同じ物理速度・深さで動作すること、L/R 差分生成、`mix = 0%` パススルー、`advanceSilence` 後の一致。

### 5.3 C++ 統合・Rust・Desktop テスト

- **`InternalEffectIntegrationTest`**：
  - `clipper`（固定 6 サンプル遅延）の PDC 整列とバイパス前後タイミング一致。
  - `compressor(clean ↔ character)`・`saturator(tape ↔ drive ↔ wavefold)`・`reverb(plate ↔ ambient)` のモード単体差替で隣接 VST3 が再ロードされないこと（`loadCount` 不変）。
  - Return バス上の `reverb(plate)` / `reverb(ambient)` が `IdleSuspension` で残響途切れを起こさず、ライブ再生とオフライン書き出しで一致すること。
  - `compressor(character)` の `internalEffectMeters` 出力確認。
- **Rust / Desktop**：全 17 エントリのカタログ・正規化・`from_kind_and_mode`・`bits` 表示フォーマット・C++ ヘッダ鮮度テスト、Score YAML import/export 往復、CLI `--native-type` / `--native-mode`、Desktop モード切替 UI・Rig 解放時 1 回コミットテストおよび `typecheck` / `build` / `test`。

---

## 6. 実装順序と作業分割（並列エージェント前提・重複防止）

共有ファイルへの同時編集と重複実装を機械的に防ぐため、**第 1 段階（直列：契約・モード一般化・共通 Airwindows 基盤・ライセンス・スタブ配線）→ 第 2 段階（5 レーン完全排他並列・worktree 分離）→ 第 3 段階（直列：統合テスト・全体検証・文書反映）** で進める。

### 重複実装・ビルド衝突を防ぐルール

- **カタログ単一正本**：Rust `InternalEffectCatalog`（`identifier` 含む）→ 生成 `InternalEffectCatalog.h` のみ。
- **Airwindows 共通部品の事前確定**：`DeterministicRng`・`AdClipOnly2Stage`・`ReverbWrapper` は第 1 段階で `AirwindowsCommon.h` に実装し、第 2 段階の A1〜A3 レーンは `AirwindowsCommon.h`・`InternalDspPrimitives.h`・`InternalEffectTestSupport.h`・`InternalEffectSmokeTest.cpp`・`CMakeLists.txt` を編集しない。
- **worktree とキャッシュ共有**：第 2 段階の 5 レーンは各自独立の git worktree と専用 CMake build ディレクトリで作業し、JUCE 再取得を避けるため `FETCHCONTENT_BASE_DIR` を共有する。A1〜A3 は `cmake --build` ＋ `ctest -R "<対象スイート>|InternalEffectSmokeTest"` で検証し、`build.ps1` は第 1 段階と第 3 段階のみで実行する。

### 第 1 段階：契約・モード一般化・共通基盤・ライセンス・スタブ配線（直列・1 エージェント）

- **所有範囲**：
  - `THIRD_PARTY_NOTICES.md`（新設：Airwindows MIT 全文と対象 9 アルゴリズム）
  - `crates/riffra-core/src/domain/plugin/internal.rs`（`CompressorMode::Character`, `SaturatorMode`, `ReverbMode`, `ParameterUnit::Bits`, 6 機能名・9 エントリ追加、`InternalEffectMode` 一般化＋`identifier` 出力の C++ ヘッダ生成・テスト更新）
  - Rust 網羅 match の機械的追随：`crates/riffra-runtime/src/{dispatcher/device.rs,score/production.rs,execution/contract.rs}`（`Bits => "bit"` 表示と単体テスト含む）、`apps/cli/src/args.rs`、`apps/desktop/src-tauri/src/types.rs` ＋ `npm run gen:types`、および `apps/desktop/src/test/support/fake-native-api.ts` の最小型追随
  - `native/audio-engine/src/effects/InternalEffectCatalog.h`（再生成）
  - `native/audio-engine/src/contract/{ExecutionGraph.h,ExecutionGraphDecoder.cpp}`、`contracts/execution-graph/`
  - `native/audio-engine/src/effects/airwindows/AirwindowsCommon.h`（`DeterministicRng`, `AdClipOnly2Stage`, `ReverbWrapper`）
  - 9 プロセッサの `output_db` 最小スタブ：`native/audio-engine/src/effects/airwindows/{ClipperProcessor,TapeSaturatorProcessor,DriveSaturatorProcessor,WavefoldSaturatorProcessor,CharacterCompressorProcessor,BitcrusherProcessor,PlateReverbProcessor,AmbientReverbProcessor,ChorusProcessor}.{h,cpp}`
  - `native/audio-engine/src/effects/InternalEffectRegistry.cpp`（`(kind, mode)` 完全分岐）、`native/audio-engine/CMakeLists.txt`（ソース＋空の 9 単体テスト `.cpp` 登録）
  - 既存 C++ テストのモード一般化追随とスモークテスト改定：`native/audio-engine/tests/effects/{InternalEffectTestSupport.h,InternalEffectSmokeTest.cpp}`（§2.3 のクリック判定・`(kind, mode)` `audibleChange`・`identifier` 表示）、`native/audio-engine/tests/plugins/PluginChainInternalEffectTest.cpp`、`native/audio-engine/tests/timeline/TimelineRecordingTest.cpp`、`native/audio-engine/tests/contract/ExecutionGraphContractTest.cpp`
- **完了条件**：`cargo test --workspace`、`.\native\audio-engine\build.ps1 -Configuration Debug`（全テストグリーン）、`npm run gen:types`、`npm run typecheck --workspace @riffra/desktop` がすべて通ること。

### 第 2 段階：完全排他 5 レーン並列実装（各レーン独立 worktree・`FETCHCONTENT_BASE_DIR` 共有）

| レーン           | 担当領域                                                                                            | 所有ファイル（排他）                                                                                                                                                                                                                                                  | 完了条件                                                                                                                                                   |
| ---------------- | --------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **A1（C++）**    | `clipper` (`ADClip8`)・`saturator(tape)` (`ToTape8`)・`saturator(drive)` (`PurestDrive`)            | `native/audio-engine/src/effects/airwindows/{ClipperProcessor,TapeSaturatorProcessor,DriveSaturatorProcessor}.{h,cpp}`、`native/audio-engine/tests/effects/{ClipperProcessorTest,TapeSaturatorProcessorTest,DriveSaturatorProcessorTest}.cpp`                         | 3 プロセッサ本実装・`ctest -R "ClipperProcessorTest\|TapeSaturatorProcessorTest\|DriveSaturatorProcessorTest\|InternalEffectSmokeTest"` 全通過             |
| **A2（C++）**    | `saturator(wavefold)` (`Fracture2`)・`compressor(character)` (`Pressure5`)・`bitcrusher` (`DeRez3`) | `native/audio-engine/src/effects/airwindows/{WavefoldSaturatorProcessor,CharacterCompressorProcessor,BitcrusherProcessor}.{h,cpp}`、`native/audio-engine/tests/effects/{WavefoldSaturatorProcessorTest,CharacterCompressorProcessorTest,BitcrusherProcessorTest}.cpp` | 3 プロセッサ本実装・`ctest -R "WavefoldSaturatorProcessorTest\|CharacterCompressorProcessorTest\|BitcrusherProcessorTest\|InternalEffectSmokeTest"` 全通過 |
| **A3（C++）**    | `reverb(plate)` (`kPlateA`)・`reverb(ambient)` (`Galactic3`)・`chorus` (`ChorusEnsemble`)           | `native/audio-engine/src/effects/airwindows/{PlateReverbProcessor,AmbientReverbProcessor,ChorusProcessor}.{h,cpp}`、`native/audio-engine/tests/effects/{PlateReverbProcessorTest,AmbientReverbProcessorTest,ChorusProcessorTest}.cpp`                                 | 3 プロセッサ本実装・`ctest -R "PlateReverbProcessorTest\|AmbientReverbProcessorTest\|ChorusProcessorTest\|InternalEffectSmokeTest"` 全通過                 |
| **B（Rust）**    | Score YAML・CLI・MCP テスト拡充                                                                     | `crates/riffra-runtime/src/score_yaml/`、`crates/riffra-runtime/src/score/production.rs`（テスト）、`apps/cli/`（テスト）、`apps/mcp/`（テスト）                                                                                                                      | 9 アルゴリズム Score 往復・モード省略／切替・CLI/MCP テスト拡充、`cargo test --workspace` 全通過                                                           |
| **C（Desktop）** | React UI・モード切替・Rig コミット修正                                                              | `apps/desktop/src/model/native-effects.ts`、`apps/desktop/src/native/api/devices.ts`、`apps/desktop/src/features/devices/{DevicesPanel.tsx,NativeEffectParameterEditor.tsx}`、`apps/desktop/src/features/rig/RigNativeParameterEditor.tsx`、`apps/desktop/src/test/`  | 全 13 機能名ピッカー・モード切替 UI・Rig ドラッグ時 1 回コミット修正・`npm run typecheck` / `build` / `test` 通過                                          |

### 第 3 段階：統合テスト・全体検証・配布ライセンス同梱・文書反映（直列・1 エージェント）

1. `native/audio-engine/tests/effects/InternalEffectIntegrationTest.cpp`（`clipper` 6 サンプル PDC 整列、3 種モード単体差替の VST3 非再ロード、Return バス上の Reverb 休止保護、`compressor(character)` GR メータリング）を実装・通過させる。
2. 配布パッケージング設定へ `THIRD_PARTY_NOTICES.md` の同梱を追加する。
3. 全レイヤー検証を通す：
   - Rust：`cargo fmt --all --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`
   - C++：`.\native\audio-engine\build.ps1 -Configuration Debug`
   - Desktop：`npm run gen:types` / `npm run typecheck --workspace @riffra/desktop` / `npm run build --workspace @riffra/desktop` / `npm run test`
4. 正本ドキュメントとスキルへ確定仕様を反映する：`docs/data-model.md`・`docs/score-yaml.md`・`docs/audio-engine.md`・`docs/ipc.md`・`agents/skills/riffra-headless/SKILL.md`。
