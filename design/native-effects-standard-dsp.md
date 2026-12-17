# ネイティブエフェクト標準 DSP 拡張（Transient Shaper / Filter / Delay / Phaser / Flanger）設計書

Riffra のネイティブエフェクト基盤上に、残りの標準 DSP 5 エフェクト（`transient_shaper`・`filter`・`delay`・`phaser`・`flanger`）を追加し、あわせて既存基盤の品質修正（SVF Bell/Shelf 対称性、レイテンシ持ちエフェクトの Dry 遅延補償、厳密テンポマップ参照、`hasPendingActivity` 委譲、`EqProcessor::tailSamples()` のスレッド安全化、録音 Processed 書き出しのトランスポート連携、種別パース単一化）を行う設計・実装計画書。上位方針は [sound-design-effects-map.md](sound-design-effects-map.md)、基盤仕様は [native-effects-foundation.md](native-effects-foundation.md) を正本とする。

---

## 1. 目的と品質基準

音色の輪郭制御（`transient_shaper`）、オートメーション連動フィルター（`filter`）、BPM 同期空間・変調（`delay` / `phaser` / `flanger`）をすべて物理単位・決定論・プロ品質の DSP で揃える。

既存の品質基準（`f64` フィルター状態・float ヘッドルーム・32 サンプル固定制御グリッド・44.1〜192 kHz 決定論）に加え、以下を必須基準とする：

- **非線形処理のエイリアシング抑制**：`filter` の Drive は **4x 線形位相 FIR オーバーサンプリング** 内で処理し、`-22 dBFS` の 5 kHz サイン波・`drive_db = 18` 入力時のエイリアシング成分を `-70 dB` 未満へ抑える（オーバーサンプリングなしでは満たせない条件）。
- **レイテンシ整合性**：`latencySamples() > 0` のエフェクトは `prepare()` 時点で固定の整数サンプル遅延を確定する。`InternalEffectRuntime` が単一の Dry 遅延リングを保持し、バイパス経路および `InternalEffectBlock::delayedDry`（内部 `mix` 用）の双方で同一の遅延済み Dry を共有することで、コムフィルターと PDC ズレを防ぐ。
- **時間軸・テンポ同期の決定論**：`delay`・`phaser`・`flanger` は制御グリッド先頭（`phase == 0`）で `TimelineTimebase` から厳密な `bpm` / `ppqPosition` を引く。レイテンシを含むグラフでのテンポ変更区間を含め、ブロックサイズ（64 / 441 / 512）およびリアルタイム／オフラインの別によらず一致した出力を返す。
- **EQ の対称性保証**：ZDF-SVF の Bell / Low Shelf / High Shelf は Andrew Simper（Cytomic）方式の正確な式を用い、クランプが生じない帯域（10 kHz 以下）で同周波数・同 Q のブーストとカットが互いに逆関数となることを保証する。

---

## 2. 既存基盤の修正と拡張

### 2.1 ZDF-SVF の Bell / Shelf 対称性修正と `EqProcessor` のスレッド安全化

1. **Cytomic Linear Trapezoidal SVF 式への修正（`InternalDspPrimitives.h`）**：
   現行の `makeBell` / `makeLowShelf` / `makeHighShelf` に振幅 $A = 10^{\text{dB}/40}$ のスケーリングを追加する（$g_0 = \tan(\pi \min(f, 0.48 f_s) / f_s)$、$g_{\max} = \tan(0.49 \pi)$）：
   - **Bell**：$g = g_0$, $k = 1 / (Q \cdot A)$, $m_0 = 1$, $m_1 = k(A^2 - 1)$, $m_2 = 0$
   - **Low Shelf**：$g = \min(g_0 / \sqrt{A}, g_{\max})$, $k = 1 / Q$, $m_0 = 1$, $m_1 = k(A - 1)$, $m_2 = A^2 - 1$
   - **High Shelf**：$g = \min(g_0 \cdot \sqrt{A}, g_{\max})$, $k = 1 / Q$, $m_0 = A^2$, $m_1 = k(1 - A)A$, $m_2 = 1 - A^2$
2. **`EqProcessor::tailSamples()` のデータ競合解消**：
   現行の `EqProcessor::tailSamples()` はオーディオスレッドが更新する平滑化状態（`enabled` / `gainDb`）をスナップショット構築スレッドから読んでいる。スレッド安全性を保証し、`adopt()` 時の古いテール残留も防ぐため、`EqProcessor::tailSamples()` は固定値 `ceil(0.5 * sampleRate)`（500 ms）を返す形へ改める。

### 2.2 レイテンシ補償 Dry 遅延・`hasPendingActivity`・安全性修正（`InternalEffectRuntime`）

1. **単一 Dry 遅延リングと `InternalEffectBlock::delayedDry`**：
   - `InternalEffectRuntime` のコンストラクタで `processor->prepare()` 完了後に `latency = processor->latencySamples()` を取得する。`latency > 0` の場合のみ 2 ch × `latency` の固定リングバッファ（`dryDelayRing`）と 2 ch × `maximumBlockSize` の読み出しバッファ（`delayedDryBuffer`）を事前確保する。
   - `process()` では、`PluginChain` の in-place 実行で入力が上書きされる前に、**必ず `processor->process(block)` より先** に入力サンプルを `dryDelayRing` へ書き込みつつ $L$ サンプル前の Dry を `delayedDryBuffer` へ取り出す。
   - `InternalEffectBlock::delayedDry` には `latency > 0` なら `delayedDryBuffer`、そうでなければ `block.input` を載せて `processor->process()` へ渡す。これにより `FilterProcessor` 側でのリング二重実装を排除する。なお `latency == 0` の in-place 実行では `delayedDry` と `block.output` が同一メモリを指すため、各プロセッサは 1 サンプルごとに `delayedDry` を読み出してから `output` へ書き込む順序を守る。
   - `fullyDry` 出力および 15 ms バイパスクロスフェードも `delayedDryBuffer` を参照し、バイパス前後で PDC と位相を一致させる。
   - `reset()` および非有限値（NaN / Inf）検出時の復旧経路では `dryDelayRing` もゼロクリアする。`advanceSilence(n)` では `dryDelayRing` を $n$ サンプル分ゼロ前進させる（$n \ge L$ なら全クリア）。
2. **`hasPendingActivity()` の委譲**：
   - `InternalEffectProcessor` に `virtual bool hasPendingActivity() const noexcept { return false; }` を追加し、`InternalEffectRuntime::hasPendingActivity()` から委譲する。これにより、長いエコーを持つ `delay` が Return バス等の `IdleSuspension` で休止してエコーが消失する問題を防ぐ。
3. **既存安全性バグの修正（`InternalEffectRuntime.cpp`）**：
   - `inputChannels[c]` が `nullptr` の場合に `nullptr + offset` を行わないよう null ガードを入れる。
   - 非有限値検出を Wet 側だけでなく、バイパス中（`fullyDry` / クロスフェード中）の Dry 出力にも適用し、入力側 NaN がバイパス経路から素通りすることを防ぐ。

### 2.3 厳密なトランスポート情報受け渡しと録音 Processed 修正

1. **`PluginTransportPosition` への `TimelineTimebase` 参照追加**：
   - `PluginTransportPosition`（`PluginTransportPosition.h`）に `const TimelineTimebase* timebase = nullptr;` を追加し、`PreparedTimeline::transportAt()` で `&timebase` を設定する（準備済みグラフはオーディオスレッド上で不変のため安全）。
   - `InternalEffectBlock`（`InternalEffectProcessor.h`）に以下を追加する：
     ```cpp
     const float* const* delayedDry = nullptr;
     double bpm = 120.0;
     double ppqPosition = 0.0;
     std::int64_t samplePosition = 0;
     bool transportPlaying = false;
     bool hasTransport = false;
     ```
   - `InternalEffectRuntime::process()` は制御グリッド先頭（`phase == 0`）、およびリセット／シーク直後の先頭部分セグメントにおいて、`transport != nullptr` であれば必須の `transport->timebase` を参照する（テスト専用の外挿分岐は持たず、単体テストでも `TimelineTimebase` を構築して渡す）。基準位置はクランプ済みの `transport->samplePosition` ではなく未クランプの `sample = timelineSample + offset` を使う：
     - `sample >= 0`：`timebase->sampleToExactTick(sample, sampleRate)` と `timebase->tempoAt(...)` から厳密な `bpm` と `ppqPosition` を算出する。
     - `sample < 0`（レイテンシ先読み区間）：`bpm = timebase->tempoAt(0)`、`ppqPosition = 0.0`、`samplePosition = sample` とし、同期 LFO は `sample < 0` の間は位相 0 に固定して不連続判定を行わない。
     - `transport == nullptr`（Rig 等）：既定 `bpm = 120.0`・`hasTransport = false` へフォールバックする。
   - ※ チェーン内で `filter` の後段に配置された同期エフェクトは、`filter` のレイテンシ分（サブミリ秒）だけ LFO 位相が遅れる仕様とする（オートメーションの `binding.inputLatency` 補正とは独立）。
2. **`TimelineEngineRecording.cpp` の修正**：
   - 録音最終化時（`TimelineEngineRecording.cpp:97-99`）に `TimelineTimebase` を値コピーして `TimelineEngine` 側へ保持し、`ArrangementCaptureSink.h` / `ArrangeRecordingSession.*` のセグメント取得 API が各セグメントの `timelineStartSample` も返すように拡張する。
   - 録音 Processed のオフライン書き出しループ（`TimelineEngineRecording.cpp:270-272`）では、対応式 `timeline = segment.timelineStartSample + (readPos - segment.rawStartSample)` から保持済み `TimelineTimebase` で `PluginTransportPosition` を組み立て、単調増加する `timelineSample` とともに渡す（ループ録音で同区間を繰り返す場合にも対応）。

### 2.4 C++ 共通 DSP プリミティブの集約（`InternalDspPrimitives.h`）

複数エフェクトでの重複実装を防ぐため、以下をすべて `InternalDspPrimitives.h` 1 箇所に集約する：

- **`ParameterSmoother` / `Crossfade` の時定数指定拡張**：`prepare(sampleRate, domain, smoothingSeconds = kParameterSmoothingSeconds)` および `prepare(sampleRate, crossfadeSeconds = kCrossfadeSeconds)` に任意時定数引数を追加する（`delay` の 20 ms 平滑化／クロスフェード等で使用）。
- **`makeBandPass(hz, sampleRate, q)`**：SVF の `SvfMix{0.0, tuning.k, 0.0}`（中心周波数 0 dB 正規化バンドパス）。
- **`softLimit(double x, double ceiling)`**：$|x| \le c/2$ は $x$、$|x| > c/2$ は $\text{sgn}(x)\cdot\left(\frac{c}{2} + \frac{c}{2}\tanh\left(\frac{|x| - c/2}{c/2}\right)\right)$（$C^1$ 連続、漸近値 $\pm c$）。
- **`FractionalDelayLine`**：`float` ストレージ（4.0 s × 192 kHz × 2 ch で約 6 MB）、`f64` 3 次 Hermite 補間、`prepare(maxSamples)` で事前確保、`clear()`・`write()`・`read(delaySamples)`・ピーク残存検知を提供。
- **`OnePoleEnvelope`**：`f64`、独立 Attack / Release 時定数（63.2% 到達係数）、解析的 `advanceSilence(n)` 対応。
- **`OnePoleAllpass`**：`f64`、$t = \tan(\pi \min(f, 0.45 f_s) / f_s)$、$a = (t - 1) / (t + 1)$、$y[n] = a \cdot x[n] + x[n-1] - a \cdot y[n-1]$（デノーマル保護付き）。
- **`DcBlocker`**：`f64`、10 Hz 1 次 HPF。
- **`TempoSyncedLfo`**：
  - `sync == true` かつ `hasTransport && transportPlaying`：`samplePosition < 0`（先読み区間）は位相 0 に固定し不連続扱いしない。`samplePosition >= 0` の制御グリッド先頭で `targetPhase = frac(ppqPosition / cycleBeats)` を参照し、`advanceSilence` 復帰直後の初回グリッドならクロスフェードなしに位相を即時スナップ（オフライン書き出しと厳密一致）、それ以外で直前期待位相との差が `> 0.01` 周期（再生開始・シーク・ループ折り返し・`sync` 切替）なら不連続フラグを立てて位相をスナップする。連続区間はサンプル単位で `bpm / (60.0 * sampleRate * cycleBeats)` 前進する。
  - `sync == false`（Hz モード）：`hasTransport && transportPlaying` の再生中は期待サンプル位置（直前 `samplePosition + elapsed`）を追い、実 `samplePosition` が期待値から飛んだ場合（再生開始・シーク・ループ）を不連続と判定して $\phi_0 = \text{frac}(\text{rate\_hz} \cdot \max(0, \text{samplePosition}) / f_s)$ へ初期化し、以降は毎サンプル `rate_hz / sampleRate` で積分する（レート一定区間ではライブ再生・シーク・オフライン書き出しが厳密一致）。停止中および `sync` 再生から停止へ移る際は直前位相から自由走行でシームレス継続する。
  - `reset()` で位相 0・不連続状態クリア、`advanceSilence(n)` で非同期位相を `rate_hz * n / sampleRate`、期待サンプル位置を `n` それぞれ進め、「次回グリッドでクロスフェードなしにスナップする」フラグを立てる。

---

## 3. ドメインモデル・カタログ・Score YAML（`riffra-core` / `riffra-runtime` / `apps/cli`）

### 3.1 `InternalEffectType`・`ParameterUnit` の拡張と単一正本化

- `InternalEffectType`（`crates/riffra-core/src/domain/plugin/internal.rs`）に 5 バリアントを追加する（すべてモードなし）：
  - `TransientShaper`（`"transient_shaper"`, 表示名 `"Transient Shaper"`）
  - `Filter`（`"filter"`, 表示名 `"Filter"`）
  - `Delay`（`"delay"`, 表示名 `"Delay"`）
  - `Phaser`（`"phaser"`, 表示名 `"Phaser"`）
  - `Flanger`（`"flanger"`, 表示名 `"Flanger"`）
- `ParameterUnit` に `Degrees`（表示単位 `"°"`、スペースなし表記、C++ `ParameterUnit::degrees`）を追加する。
- **種別パースと名称の単一化**：`riffra-core` に `InternalEffectTypeParseError`（`thiserror` の 3 バリアント：`UnknownKind` / `UnsupportedMode` / `UnknownMode`、`UnknownKind` の候補一覧はカタログから動的組み立て）と `InternalEffectType::from_kind_and_mode(kind: &str, mode: Option<&str>)`、`kind_name(self)`、`mode_name(self)` を定義する。`identifier()` も `kind_name` / `mode_name` から組み立て、`score/production.rs` と `apps/cli/src/args.rs` の重複パースをすべてこれへ一本化する。
- **離散選択肢の数値表生成**：`InternalParameterSpec` に `choice_values: &'static [f64]`（数値対応がない選択肢は空、音価の拍数・段数・スロープ dB/oct には `choices` と同長の数値配列）を持たせ、C++ 生成ヘッダ `InternalEffectCatalog.h` へ出力・鮮度テストで固定する。C++ 側での音価／段数テーブルの手書きを廃止する。
- `DOCUMENT_SCHEMA_VERSION` は `5`、`kMaximumInternalParameters` は `32` のまま維持する。

### 3.2 Score YAML 記法例

```yaml
effects:
  - id: snare-punch
    native:
      type: transient_shaper
      params:
        attack: 35
        sustain: -20
  - id: pad-sweep
    native:
      type: filter
      params:
        filter_type: low_pass
        slope: 24
        cutoff_hz: 1200
        resonance: 35
        drive_db: 6
  - id: vocal-delay
    native:
      type: delay
      params:
        routing: ping_pong
        sync: true
        note_division: 1/8d
        feedback: 40
        hp_hz: 250
        lp_hz: 4500
        ducking: 55
        mix: 25
  - id: ep-phaser
    native:
      type: phaser
      params:
        stages: 6
        sync: true
        note_division: 2/1
        depth: 65
        stereo_phase_deg: 90
        feedback: 35
        mix: 50
  - id: synth-flanger
    native:
      type: flanger
      params:
        delay_ms: 2.5
        rate_hz: 0.25
        depth: 60
        feedback: 45
        stereo_phase_deg: 90
        mix: 45
```

- `delay` のルーティング指定は `native.mode` との名称衝突を避けるため `routing`（`stereo` / `ping_pong`）とする。
- `slope: 24`・`stages: 6` のような YAML 数値は既存の `discrete_label` 規則により文字列ラベル（`"24"`, `"6"`）として照合される。

---

## 4. 標準 DSP 5 機能の詳細仕様（音質設計）

すべてのエフェクトはステレオ（2 ch）・44.1 kHz〜192 kHz 対応とし、連続パラメータの手動変更スムージングは時定数 $\tau = 5\text{ ms}$（`delay` の時間パラメータは $\tau = 20\text{ ms}$）、離散切替は 15 ms クロスフェード（`delay` の音価・同期・ルーティング切替は 20 ms クロスフェード）とする。スムーザー前進・パラメータ目標反映・ディレイ時間再計算は制御グリッド先頭（`phase == 0`）でのみ行う。

### 4.1 `transient_shaper`（`#8`）

#### 信号経路

```text
Input (L, R) ─┬─→ Stereo Link 低域リプル抑制検出（短窓ピークホールド＋2 次平滑、実測で窓確定）
              │      ├─→ Attack Pair:  Fast (1 ms / 20 ms) − Ref (attack_speed_ms / 20 ms)  → ΔAttack (dB)
              │      └─→ Sustain Pair: Slow (5 ms / sustain_release_ms) − Fast (5 ms / 35 ms) → ΔSustain (dB) × NoiseFloorGate
              │      ↓
              │      Gain_dB = clamp(attack_gain + sustain_gain, -24 dB, +24 dB) → 0.5 ms 出力平滑
              │      ↓
              └─→ Main Input (L, R) × gain ─→ Wet ─┐
                                              Dry ─┴─→ Blend (mix) → Output Trim → Output
```

#### DSP 設計

- **低域歪み対策とレベル非依存性**：ステレオリンク検出の前段で低域波形リプルを抑える前処理（短窓ピークホールドまたは 2 次平滑）を入れ、Fast（1 ms）アタック応答を損なわずに 50〜100 Hz 持続音のエンベロープ波打ちを抑える（A1 レーンで 60 Hz 持続サインの THD とバーストアタック応答を実測し、検出窓・次数とテスト閾値を合わせて確定する）。その後、各エンベロープ出力を dB 変換（下限 `-100 dBFS`）して差分を取るため、入力レベルに依存せず同じ効き方を保つ。
- **Attack / Sustain の分離とゲイン式**：
  - Attack ペアはリリースを `20 ms` に揃え、$\Delta A = \max(0.0,\ \text{fastDb} - \text{refDb})$、$\text{attackGainDb} = (\text{attack}/100) \cdot \min(\Delta A \cdot 1.5,\ 18.0)$。
  - Sustain ペアはアタックを `5 ms` に揃え、$\Delta S = \max(0.0,\ \text{slowDb} - \text{fastSusDb})$。
  - **無音ノイズ床保護**：
    - ブースト側（`sustain > 0`）：`boostGate = clamp((fastSusDb + 70.0) / 15.0, 0.0, 1.0)`（`-70 dBFS` 以下で 0、`-55 dBFS` 以上で 1）を掛け、`sustainGainDb = (sustain / 100.0) * min(ΔS * 1.5, 18.0) * boostGate`。
    - カット側（`sustain < 0`）：`cutGate = clamp((fastSusDb + 75.0) / 5.0, 0.0, 1.0)`（`-75..-70 dBFS` で滑らかに 0 へ）を掛け、`sustainGainDb = (sustain / 100.0) * min(ΔS * 1.5, 18.0) * cutGate`。
- **ステレオリンクと出力平滑**：L/R 共通の合計ゲインを `[-24 dB, +24 dB]` に制限し、`0.5 ms` の 1 次平滑を通して適用する。
- **レイテンシ / テール**：`0` samples / `0` samples。`advanceSilence(n)` で前段検出状態・4 エンベロープ・出力平滑器を解析的に減衰させる。

#### パラメータ一覧

| index | id                   | 単位    | 範囲            | 既定値  | カーブ | automatable | 備考                                      |
| ----: | -------------------- | ------- | --------------- | ------- | ------ | ----------- | ----------------------------------------- |
|     0 | `attack`             | Percent | `-100.0..100.0` | `0.0`   | Linear | `true`      | 負=丸める / 正=輪郭強調                   |
|     1 | `sustain`            | Percent | `-100.0..100.0` | `0.0`   | Linear | `true`      | 負=タイト化 / 正=余韻強調                 |
|     2 | `attack_speed_ms`    | Ms      | `5.0..50.0`     | `15.0`  | Log2   | `true`      | Attack 基準エンベロープ窓（検出窓と整合） |
|     3 | `sustain_release_ms` | Ms      | `80.0..1000.0`  | `350.0` | Log2   | `true`      | Sustain 遅側エンベロープ窓                |
|     4 | `mix`                | Percent | `0.0..100.0`    | `100.0` | Linear | `true`      | パラレル Dry/Wet                          |
|     5 | `output_db`          | Db      | `-24.0..24.0`   | `0.0`   | Linear | `true`      | 最終出力トリム                            |

---

### 4.2 `filter`（`#9`）

#### 信号経路

```text
Input (L, R) ─┬─→ 4x Linear-Phase FIR Oversampling Upsample (double, useIntegerLatency = true)
              │      ↓
              │   Pre-Filter Drive (drive_db, ピーク保存型 tanh 飽和)
              │      ↓
              │   ZDF-SVF Stage 1 (LP / BP / HP, f64) → softLimit(±4.0) → [24 dB/oct 時] Stage 2 (f64)
              │      ↓
              │   4x Linear-Phase FIR Oversampling Downsample ────────────→ Wet ─┐
              └─→ block.delayedDry (Runtime 提供の L サンプル遅延 Dry) ──→ Dry ─┴─→ Blend (mix) → Output Trim → Output
```

#### DSP 設計

- **4x オーバーサンプリングと固定整数レイテンシ**：
  - `juce::dsp::Oversampling<double>(2, 2, juce::dsp::Oversampling<double>::filterHalfBandFIREquiripple, true, true)` を `prepare()` で初期化し常時稼働させる（`useIntegerLatency = true` により Thiran 全域通過で端数遅延を整数サンプルへ補償）。
  - `latencySamples()` は `static_cast<int>(std::lround(oversampling->getLatencyInSamples()))` の固定整数値を返す。
  - `mix` の Dry 側には `InternalEffectRuntime` が提供する `block.delayedDry` を直接使う。
- **Drive（0 dBFS ピーク保存・0 dB 厳密恒等飽和）**：
  - $k = 10^{\text{drive\_db}/20} - 1.0$ として、$k < 10^{-6}$ では $y = x$、$k \ge 10^{-6}$ では $y = \dfrac{\tanh(k \cdot x)}{\tanh(k)}$ を適用する。ジッパーノイズを防ぐため、`k` は 4x 領域のセグメント内（`4 * kControlGridSamples`）で `SegmentRamp` によりサンプル単位に線形ランプさせる。
  - `drive_db = 0.0` で厳密に恒等写像（$C^\infty$ 連続）、$|x| = 1.0$（0 dBFS）のピークを全レンジで厳密に保存する。一方、小信号ゲインは $k / \tanh(k)$（`drive_db = 24` で約 `+23.4 dB`）持ち上がるコンプレッサー的な挙動となるため、最終的な音量バランスは `output_db` で補正する前提とする。
- **ZDF-SVF とレゾナンス上限設計**：
  - 4x レート（$4 f_s$）で ZDF-SVF を駆動し、`phase == 0` の制御グリッドで `SvfStage::moveTo(coeffs, 4 * kControlGridSamples)`（128 サンプル）を設定、オーバーサンプル 1 サンプルごとに `advance()` を呼ぶ。
  - `resonance`（`0..100%`、$r = \text{resonance}/100$）の Q 配分（12 / 24 dB/oct ともに最大ピークを約 `+18.2 dB` で揃える）：
    - `12 dB/oct`：$Q = 0.70710678 \cdot (8.0 / 0.70710678)^r$（0% = Butterworth、100% = $Q = 8.0$、+18.1 dB）。
    - `24 dB/oct`：1 段目は Butterworth $Q_1 = 0.54119610$（カットオフで約 `-5.3 dB`）に固定し、2 段目のみ $Q_2 = 1.30656296 \cdot (15.0 / 1.30656296)^r$ へ掃引する（0% = 4 次 Butterworth、100% で $0.5412 \times 15.0 \approx 8.12$ = 約 `+18.2 dB`）。
  - 段間に `softLimit(x, 4.0)` を置き、高レゾナンス＋大入力での異常発散を防ぐ。
  - `filter_type` および `slope` の切替は 15 ms クロスフェード（`SvfCoefficients` ブレンド）とする。
- **レイテンシ / テール / リセット**：レイテンシ = 4x OS の固定整数サンプル数。テール = `ceil(1.5 * sampleRate)`（1.5 秒、低域高 Q 減衰を考慮）。`reset()` で `oversampling->reset()` と SVF リセットを実行する。`advanceSilence(n)` は `EqProcessor` と同様に、休止時点ですでに十分減衰済みである前提のもと毎回無条件に信号状態（`oversampling->reset()` と SVF 状態）をクリアし、パラメータスムーザーのみ `n` サンプル前進させる。

#### パラメータ一覧

| index | id            | 単位     | 範囲                                   | 既定値       | カーブ   | automatable | 備考                           |
| ----: | ------------- | -------- | -------------------------------------- | ------------ | -------- | ----------- | ------------------------------ |
|     0 | `filter_type` | Discrete | `["low_pass","band_pass","high_pass"]` | `"low_pass"` | Discrete | `false`     | 15 ms クロスフェード           |
|     1 | `slope`       | Discrete | `["12","24"]`                          | `"24"`       | Discrete | `false`     | dB/oct（15 ms クロスフェード） |
|     2 | `cutoff_hz`   | Hz       | `20.0..20000.0`                        | `1000.0`     | Log2     | `true`      | オクターブ等間隔スウィープ     |
|     3 | `resonance`   | Percent  | `0.0..100.0`                           | `15.0`       | Linear   | `true`      | 0%=Butterworth, 最大 ~+18.5 dB |
|     4 | `drive_db`    | Db       | `0.0..24.0`                            | `0.0`        | Linear   | `true`      | 4x OS 内ピーク保存飽和         |
|     5 | `mix`         | Percent  | `0.0..100.0`                           | `100.0`      | Linear   | `true`      | Dry/Wet                        |
|     6 | `output_db`   | Db       | `-24.0..24.0`                          | `0.0`        | Linear   | `true`      | 最終出力トリム                 |

---

### 4.3 `delay`（`#13`）

#### 信号経路

```text
Dry (L, R) ─┬─→ Stereo Link Envelope (5 ms / 150 ms) → Ducking Gain (0..1)
            │
            ├─→ Input + Feedback Routing Matrix (stereo ↔ ping_pong 20 ms クロスフェード)
            │      ↓
            │   Loop HPF (12 dB/oct SVF, f64) → Loop LPF (12 dB/oct SVF, f64) → softLimit(±4.0)
            │      ↓
            │   FractionalDelayLine (L, R, 最大 4.0 s, float ストレージ / f64 3 次 Hermite 補間)
            │      ├─→ × feedback → Feedback Routing Matrix へ帰還
            │      └─→ Tap Out × Ducking Gain → Wet ─┐
            └──────────────────────────────────── Dry ─┴─→ Blend (mix) → Output Trim → Output
```

#### DSP 設計

- **音価テーブル（14 種・拍数はカタログ生成 `choiceValues` から参照）**：
  - `"1/1"` (4.0), `"1/2d"` (3.0), `"1/2"` (2.0), `"1/2t"` (4/3), `"1/4d"` (1.5), `"1/4"` (1.0), `"1/4t"` (2/3), `"1/8d"` (0.75), `"1/8"` (0.5), `"1/8t"` (1/3), `"1/16d"` (0.375), `"1/16"` (0.25), `"1/16t"` (1/6), `"1/32"` (0.125)。
  - 実効ディレイ時間は `[0.001, 4.0]` 秒へクランプする（低 BPM 時の `1/1` 等は 4.0 秒上限にクランプされる仕様とする）。
- **ルーティング（`stereo` / `ping_pong`）と帰還**：
  - `stereo`：L 入力 + `fb * L_tap` → L ループフィルタ → L ライン、R 入力 + `fb * R_tap` → R ループフィルタ → R ライン。
  - `ping_pong`：モノラル加算入力 `0.5 * (L + R)` + `fb * R_tap` → L ループフィルタ → L ライン、`fb * L_tap` → R ループフィルタ → R ライン（各ホップごとに `feedback` 倍で左右交互に等比減衰）。
  - ループフィルタを「入力＋帰還 → フィルタ → ライン書き込み」へ配置することで、1 発目のエコーから自然に帯域整理され、反復ごとにさらに丸まる。
  - `routing` 切替時は入力・帰還行列の重みを 20 ms クロスフェードする。
- **ピッチ揺れを抑えた時間切替**：
  - `sync`・`note_division` の離散切替時は、旧遅延長と新遅延長を **20 ms デュアルタップ・クロスフェード** で切り替える。クロスフェード中に再切替が発生した場合は、優勢でない側のタップを捨てて新しいターゲット遅延長へ切り替える。
  - 連続パラメータ `time_ms`・`stereo_offset_ms` およびテンポ変化は時定数 $\tau = 20\text{ ms}$ で滑らかに追従する。
- **ドライ連動ダッキング**：Dry 入力のステレオリンク・エンベロープ（5 ms / 150 ms）が `-36 dBFS` を超えた超過量（最大 36 dB）に比例して、最大 `-24 dB × (ducking / 100.0)` だけ Wet 出力のみを減衰させる。
- **レイテンシ / テール / 休止保護**：
  - レイテンシ `0` samples。
  - `tailSamples()` はスレッド安全な固定値 `ceil(2.0 * sampleRate)`（2 秒）を返す。
  - `hasPendingActivity()` はディレイライン内に `-120 dBFS`（`1e-6`）を超える残存信号がある間 `true` を返し、`IdleSuspension` による長いエコー消失を防ぐ。`advanceSilence(n)` はライン全クリア＋エンベロープ／スムーザー前進とする。

#### パラメータ一覧

| index | id                 | 単位     | 範囲                     | 既定値     | カーブ   | automatable | 備考                   |
| ----: | ------------------ | -------- | ------------------------ | ---------- | -------- | ----------- | ---------------------- |
|     0 | `routing`          | Discrete | `["stereo","ping_pong"]` | `"stereo"` | Discrete | `false`     | 20 ms クロスフェード   |
|     1 | `sync`             | Bool     | `false/true`             | `true`     | Discrete | `false`     | BPM 音価同期           |
|     2 | `note_division`    | Discrete | 14 種（上記）            | `"1/8"`    | Discrete | `false`     | `sync = true` 時       |
|     3 | `time_ms`          | Ms       | `1.0..2000.0`            | `250.0`    | Log2     | `true`      | `sync = false` 時      |
|     4 | `stereo_offset_ms` | Ms       | `-50.0..50.0`            | `0.0`      | Linear   | `true`      | R 側時間差             |
|     5 | `feedback`         | Percent  | `0.0..95.0`              | `35.0`     | Linear   | `true`      | 安全制限付き           |
|     6 | `hp_hz`            | Hz       | `20.0..2000.0`           | `120.0`    | Log2     | `true`      | ループ内 12 dB/oct HPF |
|     7 | `lp_hz`            | Hz       | `500.0..20000.0`         | `6000.0`   | Log2     | `true`      | ループ内 12 dB/oct LPF |
|     8 | `ducking`          | Percent  | `0.0..100.0`             | `0.0`      | Linear   | `true`      | Dry 連動 Wet 減衰      |
|     9 | `mix`              | Percent  | `0.0..100.0`             | `30.0`     | Linear   | `true`      | Dry/Wet                |
|    10 | `output_db`        | Db       | `-24.0..24.0`            | `0.0`      | Linear   | `true`      | 最終出力トリム         |

---

### 4.4 `phaser`（`#14`）

#### DSP 設計

- **縦続オールパスと帰還**：最大 12 段の `OnePoleAllpass`（`f64`）を L/R 各チャンネルに保持し、`stages`（`["2","4","6","8","12"]`、数値は `choiceValues` から参照）で選ばれたタップ出力を出力および帰還元の双方に使う。`stages` 切替時は旧タップと新タップを 15 ms クロスフェードし、そのブレンド結果を出力と帰還元の双方へ供給する。帰還経路には `softLimit(x, 4.0)` と `feedback / 100.0`（`-0.9..+0.9`、1 サンプル遅延）を置く。
- **対数領域 LFO 掃引と不連続クロスフェード**：
  - LFO 音価（12 種、`choiceValues` から参照）：`"4/1"` (16.0), `"2/1"` (8.0), `"1/1"` (4.0), `"1/2d"` (3.0), `"1/2"` (2.0), `"1/2t"` (4/3), `"1/4d"` (1.5), `"1/4"` (1.0), `"1/4t"` (2/3), `"1/8d"` (0.75), `"1/8"` (0.5), `"1/16"` (0.25)。
  - `TempoSyncedLfo` のサイン波 $l \in [-1, 1]$（R 側は `stereo_phase_deg / 360.0` シフト）に対し、中心周波数 $f_{\text{mod}} = \text{clamp}(\text{center\_hz} \cdot 2^{2.5 \cdot (\text{depth}/100) \cdot l},\ 40.0,\ \min(18000.0, 0.45 f_s))$。
  - シーク・ループ折り返し・`sync` 切替で LFO 位相が不連続にスナップした際は、オールパス中心周波数 `f_mod` を対数領域で **5 ms ランプ** させ、クリックを抑えながら同期位相へ正確に着地させる。
- **レイテンシ / テール**：`0` samples / `ceil(0.3 * sampleRate)`（300 ms）。

#### パラメータ一覧

| index | id                 | 単位     | 範囲                     | 既定値  | カーブ   | automatable | 備考                 |
| ----: | ------------------ | -------- | ------------------------ | ------- | -------- | ----------- | -------------------- |
|     0 | `stages`           | Discrete | `["2","4","6","8","12"]` | `"6"`   | Discrete | `false`     | 15 ms クロスフェード |
|     1 | `sync`             | Bool     | `false/true`             | `false` | Discrete | `false`     | BPM 音価同期         |
|     2 | `rate_hz`          | Hz       | `0.05..10.0`             | `0.4`   | Log2     | `true`      | `sync = false` 時    |
|     3 | `note_division`    | Discrete | LFO 12 種（上記）        | `"1/1"` | Discrete | `false`     | `sync = true` 時     |
|     4 | `depth`            | Percent  | `0.0..100.0`             | `65.0`  | Linear   | `true`      | 最大 ±2.5 oct        |
|     5 | `center_hz`        | Hz       | `100.0..6000.0`          | `800.0` | Log2     | `true`      | 掃引中心周波数       |
|     6 | `feedback`         | Percent  | `-90.0..90.0`            | `35.0`  | Linear   | `true`      | 双極フィードバック   |
|     7 | `stereo_phase_deg` | Degrees  | `0.0..180.0`             | `90.0`  | Linear   | `true`      | L/R LFO 位相差       |
|     8 | `mix`              | Percent  | `0.0..100.0`             | `50.0`  | Linear   | `true`      | 50% で最深ノッチ     |
|     9 | `output_db`        | Db       | `-24.0..24.0`            | `0.0`   | Linear   | `true`      | 最終出力トリム       |

---

### 4.5 `flanger`（`#14`）

#### DSP 設計

- **極短変調ディレイライン**：`FractionalDelayLine`（最大 25 ms を `prepare()` で事前確保、3 次 Hermite 補間）。
- **指数遅延変調と不連続クロスフェード**：`TempoSyncedLfo`（`phaser` と同じ 12 種音価・`stereo_phase_deg`）のサイン波 $l \in [-1, 1]$ に対し、遅延時間 $d = \text{clamp}(\text{delay\_ms} \cdot 2^{1.5 \cdot (\text{depth}/100) \cdot l},\ 0.2,\ 20.0)\text{ ms}$。位相不連続スナップ時は旧遅延読み出しタップと新遅延読み出しタップを **5 ms クロスフェード** し、混合後の出力を帰還元にも使うことでクリックを防ぎながら同期位相へ正確に着地させる。
- **双極フィードバックと DC 保護**：読み出し値に `DcBlocker`（10 Hz HPF）→ `softLimit(x, 4.0)` → `feedback / 100.0`（`-0.9..+0.9`）を掛けて入力へ帰還する。
- **レイテンシ / テール**：`0` samples / `ceil(0.5 * sampleRate)`（500 ms）。

#### パラメータ一覧

| index | id                 | 単位     | 範囲          | 既定値  | カーブ   | automatable | 備考              |
| ----: | ------------------ | -------- | ------------- | ------- | -------- | ----------- | ----------------- |
|     0 | `sync`             | Bool     | `false/true`  | `false` | Discrete | `false`     | BPM 音価同期      |
|     1 | `rate_hz`          | Hz       | `0.05..10.0`  | `0.3`   | Log2     | `true`      | `sync = false` 時 |
|     2 | `note_division`    | Discrete | LFO 12 種     | `"2/1"` | Discrete | `false`     | `sync = true` 時  |
|     3 | `delay_ms`         | Ms       | `0.3..15.0`   | `2.5`   | Log2     | `true`      | ベース遅延時間    |
|     4 | `depth`            | Percent  | `0.0..100.0`  | `60.0`  | Linear   | `true`      | 指数遅延変調深さ  |
|     5 | `feedback`         | Percent  | `-90.0..90.0` | `40.0`  | Linear   | `true`      | 双極＋DC 保護     |
|     6 | `stereo_phase_deg` | Degrees  | `0.0..180.0`  | `90.0`  | Linear   | `true`      | L/R LFO 位相差    |
|     7 | `mix`              | Percent  | `0.0..100.0`  | `50.0`  | Linear   | `true`      | Dry/Wet           |
|     8 | `output_db`        | Db       | `-24.0..24.0` | `0.0`   | Linear   | `true`      | 最終出力トリム    |

---

## 5. 画面（`apps/desktop`）

- `npm run gen:types` で更新された `InternalEffectType`・`ParameterUnit` を取り込む。
- `apps/desktop/src/model/native-effects.ts` の `NATIVE_EFFECTS` に 5 種（Transient Shaper / Filter / Delay / Phaser / Flanger）を追加する（`PluginPicker`・Track/Bus/Master/Rig の追加メニューはこれを自動参照する）。
- `apps/desktop/src/features/devices/NativeParameterControls.tsx` の `draftReadout` で `'°'` にスペースを入れない（`90°` 表記）。
- 汎用パラメータ UI・ライブプレビュー・オートメーション連携は既存の `DeviceParameterInfo` 駆動でそのまま動作するため、TS 側へのパラメータ定義ハードコードは行わない。

---

## 6. テスト

### 6.1 既存テストの拡張

- **`EqProcessorTest`**：10 kHz 以下の帯域で Bell +9 dB / -9 dB 直列フラット復帰（`< 1e-4`）、Low/High Shelf の中心周波数中間ゲイン（+6 dB 設定で +3 dB ±0.3 dB）および +6 dB / -6 dB 直列フラット復帰（`< 1e-4`）。
- **`InternalEffectSmokeTest`**：全 8 種（既存 3 ＋ 新規 5）に対して数値安全・NaN 復旧（バイパス中 Dry 側 NaN 含む）・DC 非蓄積・リセット決定論・ブロックサイズ非依存（64 / 441 / 512、オートメーション付き含む）・スムージング・バイパスクロスフェード（`latencySamples()` シフト対応）・44.1〜192 kHz 耐性を自動検証。

### 6.2 新規 DSP 単体テスト（`native/audio-engine/tests/effects/`）

- **`TransientShaperProcessorTest`**：デフォルトパススルー一致、`attack > 0` でバースト先頭 10 ms のピーク上昇、`attack < 0` で低下、`sustain > 0` で減衰区間のエネルギー増加、`sustain < 0` で減少、無音フロア（`-80 dBFS` ノイズ）で `sustain = +100%` がノイズを持ち上げないこと、60 Hz 持続サイン + `attack = ±100%` での THD（A1 で検出方式と実測閾値を固定）、ステレオリンク一致、入力レベル -6 dB / -24 dB でのゲイン量一致、`advanceSilence` 一致。
- **`FilterProcessorTest`**：LP / BP / HP の通過域・阻止域減衰特性（12 / 24 dB/oct）、44.1 kHz での 18 kHz まで通過域平坦性（±0.5 dB）、12 / 24 dB/oct ともに `resonance = 100%` の 0 dBFS サイン掃引で最大ピーク `+18 dB ± 1.5 dB`、`-18 dBFS` RMS ノイズへの `drive_db` 0→24 dB で出力ピーク `<= 0 dBFS` かつ RMS 単調増加、`-22 dBFS` の 5 kHz サイン + `drive_db = 18` でのエイリアシング成分 `< -70 dB`、`latencySamples() > 0` がパラメータ変更で不変、`mix = 0%` で遅延シフト後の Dry と一致、急峻な `cutoff_hz` オートメーションでクリック・発散なし。
- **`DelayProcessorTest`**：`sync = true`（BPM 120・`1/8` = 250 ms、BPM 150・`1/8` = 200 ms）でのインパルス到達位置精度、`stereo` vs `ping_pong` の L/R 交互反復、1 発目のエコーから `hp_hz` / `lp_hz` が効いていること、`feedback = 95%` + 0 dBFS 連続入力で非発散、`ducking = 100%` で Dry 発音中のみ Wet が減衰すること、音価・ルーティング切替時のクリック不在、`hasPendingActivity()` がエコー残存中に `true` を返し減衰後に `false` へ戻ること。
- **`PhaserProcessorTest`**：`stages` 2 / 6 / 12 でのノッチ数・周波数応答変化、`sync = true` で異なるブロックサイズ（64 vs 512）およびシーク再開後の LFO 位相一致（5 ms クロスフェード後のクリック不在含む）、`stereo_phase_deg = 90` での L/R 差分生成、双極フィードバックでの安定性、`stages` 切替時のクリック不在。
- **`FlangerProcessorTest`**：極短遅延コムノッチ形成、`sync = true` でのブロックサイズ非依存・シーク決定論（5 ms クロスフェード後のクリック不在含む）、`stereo_phase_deg = 90` でのステレオ広がり、`feedback = ±90%` での DC 非蓄積・非発散。
- **`InternalEffectIntegrationTest`**：
  - `filter` を含むチェーンの PDC 整列・バイパス前後でのタイミング一致。
  - **レイテンシを持つグラフ（`filter` を含む）でのテンポ変更** における `delay` / `phaser` / `flanger` の可変ブロック長（64 / 441 / 512）vs `OfflineRenderer` 一致。
  - Return バスに配置した長い `delay`（90 BPM・`1/1` = 2.67 s）が `IdleSuspension` で消えず、ライブとオフライン書き出しで一致すること。
  - 録音 Processed 書き出しで同期 `delay` がプロジェクト BPM に追随すること。

### 6.3 Rust / Desktop テスト

- `riffra-core`：8 種すべてのカタログ一貫性・正規化往復・`from_kind_and_mode` / `kind_name` / `mode_name` 往復・`choice_values` 整合・C++ 生成ヘッダ鮮度検証。
- `riffra-runtime` / `apps/cli` / `apps/cli/src/mcp`：5 種の Score YAML import/export 往復（`slope: 24`, `stages: 6`, `note_division: 1/8d`, `routing: ping_pong` 含む）、`mix.automation` 物理値往復、`effect.native.set`、`°` フォーマット、CLI パース統一。
- `apps/desktop`：`npm run typecheck` / `build` / `test`（`PluginPicker` への 5 種追加・`°` 表示確認）。

---

## 7. 実装順序と作業分割（並列エージェント前提・重複防止）

共有ファイルへの同時編集と重複実装を機械的に防ぐため、**第 1 段階（直列：契約・機械的追随・共通プリミティブ・スタブ配線）→ 第 2 段階（4 レーン完全排他並列・worktree 分離）→ 第 3 段階（直列：統合テスト・全体検証・文書反映）** で進める。

### 重複実装・ビルド衝突を防ぐルール

- **カタログと数値表の単一正本**：Rust `InternalEffectCatalog`（`choice_values` 含む）→ 生成 `InternalEffectCatalog.h` のみ。C++ 側で音価や段数の表を手書きしない。
- **種別パース単一化**：`InternalEffectType::from_kind_and_mode` を `riffra-core` に置き、Score・CLI はそれを呼ぶだけとする。
- **C++ 共通部品の事前確定**：`FractionalDelayLine`・`OnePoleEnvelope`・`OnePoleAllpass`・`DcBlocker`・`softLimit`・`TempoSyncedLfo`・`makeBandPass`・可変時定数 `ParameterSmoother` / `Crossfade` はすべて第 1 段階で `InternalDspPrimitives.h` に実装し、第 2 段階の A1 / A2 レーンは `InternalDspPrimitives.h`・`InternalEffectTestSupport.h`・`CMakeLists.txt` を編集しない。
- **worktree と専用ビルドディレクトリ分離**：第 2 段階の 4 レーンは各自独立の git worktree と専用 CMake build ディレクトリで作業する。A1 / A2 の検証は `cmake --build` と対象スイートの `ctest -R <Suite>` に限定し、サイドカー導入を伴う `build.ps1` は第 1 段階と第 3 段階のみで実行する。

### 第 1 段階：契約・機械的追随・共通基盤・スタブ配線（直列・1 エージェント）

- **所有範囲**：
  - `crates/riffra-core/src/domain/plugin/internal.rs`（5 種追加、`ParameterUnit::Degrees`、`choice_values`、`InternalEffectTypeParseError`、`from_kind_and_mode` / `kind_name` / `mode_name`、カタログ・テスト・C++ ヘッダ生成更新）
  - Rust 網羅 match の機械的追随：`crates/riffra-runtime/src/dispatcher/device.rs`（`Degrees => "°"`・スペースなし整形と単体テスト追加）、`crates/riffra-runtime/src/score/production.rs`（`from_kind_and_mode` / `kind_name` へ置換）、`apps/cli/src/args.rs`（`from_kind_and_mode` へ置換）
  - `native/audio-engine/src/effects/InternalEffectCatalog.h`（`RIFFRA_UPDATE_INTERNAL_EFFECT_CATALOG=1` で再生成）
  - `native/audio-engine/src/contract/{ExecutionGraph.h,ExecutionGraphDecoder.cpp}`、`contracts/execution-graph/`
  - `native/audio-engine/src/plugins/PluginTransportPosition.h`、`src/timeline/{PreparedTimeline.h,TimelineEngine.h,TimelineEngineRecording.cpp}`、`src/recording/{ArrangementCaptureSink.h,ArrangeRecordingSession.*}`
  - `native/audio-engine/src/effects/InternalDspPrimitives.h`（SVF Bell/Shelf 対称性修正 ＋ 第 2 段階用共通プリミティブ一式）
  - `native/audio-engine/src/effects/{InternalEffectProcessor.h,InternalEffectRuntime.h,InternalEffectRuntime.cpp,EqProcessor.cpp}`（`hasPendingActivity`、`delayedDry` リング、厳密テンポ参照、null/NaN 修正、`EqProcessor::tailSamples()` 固定化）
  - `native/audio-engine/src/effects/{TransientShaperProcessor,FilterProcessor,DelayProcessor,PhaserProcessor,FlangerProcessor}.{h,cpp}`（`output_db` の平滑化ゲインのみ適用する最小スタブ）、`InternalEffectRegistry.cpp`、`CMakeLists.txt`（ソースと空の 5 単体テスト `.cpp` を登録）
  - `native/audio-engine/tests/effects/{InternalEffectTestSupport.h,InternalEffectSmokeTest.cpp,EqProcessorTest.cpp}`（全 8 種対応・`audibleChange` の `output_db` 登録・`latencySamples()` 対応・transport 付き `render` 補助・EQ 対称性テスト）
  - `apps/desktop/src-tauri/src/types.rs` ＋ `npm run gen:types` 実行
- **完了条件**：`cargo test --workspace`、`.\native\audio-engine\build.ps1 -Configuration Debug`（全テストグリーン）、`npm run gen:types` がすべて通ること。

### 第 2 段階：完全排他 4 レーン並列実装（各レーン独立 worktree）

| レーン           | 担当領域                         | 所有ファイル（排他）                                                                                                                                                                               | 完了条件                                                                                                            |
| ---------------- | -------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| **A1（C++）**    | `transient_shaper` ＋ `filter`   | `native/audio-engine/src/effects/{TransientShaperProcessor,FilterProcessor}.{h,cpp}`、`native/audio-engine/tests/effects/{TransientShaperProcessorTest,FilterProcessorTest}.cpp`                   | 2 プロセッサ本実装・専用 build で `ctest -R "TransientShaperProcessorTest\|FilterProcessorTest"` 全通過             |
| **A2（C++）**    | `delay` ＋ `phaser` ＋ `flanger` | `native/audio-engine/src/effects/{DelayProcessor,PhaserProcessor,FlangerProcessor}.{h,cpp}`、`native/audio-engine/tests/effects/{DelayProcessorTest,PhaserProcessorTest,FlangerProcessorTest}.cpp` | 3 プロセッサ本実装・専用 build で `ctest -R "DelayProcessorTest\|PhaserProcessorTest\|FlangerProcessorTest"` 全通過 |
| **B（Rust）**    | Score YAML・CLI・MCP テスト拡充  | `crates/riffra-runtime/src/score_yaml/`、`crates/riffra-runtime/src/score/production.rs`（テスト）、`apps/cli/`（テスト）、`apps/cli/src/mcp/`（テスト）                                           | 5 種 Score 往復・`mix.automation`・CLI/MCP テスト拡充、`cargo test --workspace` 全通過                              |
| **C（Desktop）** | React UI・モデル                 | `apps/desktop/src/model/native-effects.ts`、`apps/desktop/src/features/devices/NativeParameterControls.tsx`、`apps/desktop/src/test/`                                                              | 5 種ピッカー追加・`°` 表示・`npm run typecheck` / `build` / `test` 通過                                             |

### 第 3 段階：統合テスト・全体検証・文書反映（直列・1 エージェント）

1. `native/audio-engine/tests/effects/InternalEffectSmokeTest.cpp`（必要に応じて `filter` / `delay` / `phaser` / `flanger` の `audibleChange` を代表的パラメータへ調整、`transient_shaper` は `output_db` 維持）および `InternalEffectIntegrationTest.cpp`（レイテンシありグラフでのテンポ変更・Return バス休止保護・録音 Processed 書き出し同期・`filter` PDC 整列）を実装・通過させる。
2. 全レイヤー検証を通す：
   - Rust：`cargo fmt --all --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`
   - C++：`.\native\audio-engine\build.ps1 -Configuration Debug`
   - Desktop：`npm run gen:types` / `npm run typecheck --workspace @riffra/desktop` / `npm run build --workspace @riffra/desktop` / `npm run test`
3. 正本ドキュメントとスキルへ確定仕様を反映する：`docs/data-model.md`・`docs/score-yaml.md`・`docs/audio-engine.md`（Bell の Q 定義更新含む）・`docs/ipc.md`・`agents/skills/riffra-headless/SKILL.md`。
