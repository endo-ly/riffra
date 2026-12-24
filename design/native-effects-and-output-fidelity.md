# 内蔵エフェクトの拡充と出力経路の素通し 設計書

内蔵エフェクトに `gate`・`limiter`・`tremolo`・`reverb:room` を加え、名前から働きを読み取れないパラメータを置き換える。あわせて、再生と書き出しの最終段から自動の音量加工を取り除き、ミックスの結果がそのまま出力になる経路にする。1 つの PR で実施する。

既存の動作はコードを基準とする。`design/` のほかの文書は作成時のメモであり、コードと一致するとは限らないので、実装の根拠にしない。

---

## 1. 目的と原則

| 原則                   | 内容                                                                                          |
| ---------------------- | --------------------------------------------------------------------------------------------- |
| 音量を決めるのは曲     | 音量・天井・歪みは、曲のエフェクト列とゲインだけで決まる。Runtime は黙って加工しない          |
| 再生と書き出しは同じ音 | どちらの最終段にも加工を置かない。32-bit float のまま渡し、0 dBFS を超える値も保つ            |
| 保護は止めるだけ       | 異常な大音量と非有限値には、音を丸めず出力を止めて知らせる                                    |
| 名前と向きが自明       | パラメータ名は音の変化を表し、値を上げるとその名前の働きが強くなる。原典の固有名は出さない    |
| 置き換えは一直線       | 旧名の別名・読み替え・互換分岐をリポジトリに置かない。既存データは 9 章の一時スクリプトで移す |

カタログは 13 種 17 エントリから 16 種 21 エントリになる。`DOCUMENT_SCHEMA_VERSION` は 6 のままにする。文書の構造は変わらず、旧パラメータを含む文書は既存のカタログ検証が `effect '<種別>' has no parameter '<ID>'` で拒否するためである。

---

## 2. カタログ（`crates/riffra-core/src/domain/plugin/internal.rs`）

### 2.1 種別

`InternalEffectType` に `Gate`・`Limiter`・`Tremolo`、`ReverbMode` に `Room` を加える。`specs` の長さは 21 とし、並びは次のとおり。

`eq` → `compressor:clean` → `compressor:character` → **`gate`** → **`limiter`** → `utility` → `transient_shaper` → `filter` → `delay` → `phaser` → `flanger` → **`tremolo`** → `clipper` → `saturator:tape` → `saturator:drive` → `saturator:wavefold` → `bitcrusher` → `reverb:plate` → **`reverb:room`** → `reverb:ambient` → `chorus`

| 種別          | `display_name` | `supports_sidechain` | `reports_gain_reduction` |
| ------------- | -------------- | -------------------- | ------------------------ |
| `gate`        | `Gate`         | `true`               | `true`                   |
| `limiter`     | `Limiter`      | `false`              | `true`                   |
| `tremolo`     | `Tremolo`      | `false`              | `false`                  |
| `reverb:room` | `Reverb`       | `false`              | `false`                  |

- `InternalEffectSpec` に `reports_gain_reduction: bool` を加える。`true` は `compressor` の 2 モード・`gate`・`limiter` だけとする。
- `mode_name()` 末尾の `_ => None` は、モードを持たない種別をすべて列挙する形へ変える。
- `reverb` の省略時モードは `plate` のまま変えない。
- 生成コードのテンプレートでは、C++ の `InternalEffectKind` に `gate, limiter, tremolo`、`InternalEffectMode` に `room`、`InternalEffectSpec` の `supportsSidechain` の次に `bool reportsGainReduction = false;` を加え、行の出力にも同じ順で値を足す。

### 2.2 変更するパラメータ

表にないパラメータは ID・範囲・既定値を変えない。`%` は `ParameterUnit::Percent`、自動化の列は `automatable` を表す。

**`compressor:clean`** — `sc_hpf_hz` を次の 3 つに置き換える。位置は `knee_db` と `makeup_db` の間とする。

| ID           | 表示名              | 単位     | 範囲・選択肢             | 既定値                    | カーブ   | 自動化 |
| ------------ | ------------------- | -------- | ------------------------ | ------------------------- | -------- | ------ |
| `sc_mode`    | Sidechain Filter    | Discrete | `high_pass`, `band_pass` | `high_pass`               | Discrete | 不可   |
| `sc_freq_hz` | Sidechain Frequency | Hz       | 20 〜 16000              | 20                        | Log2     | 可     |
| `sc_q`       | Sidechain Q         | Q        | 0.2 〜 16                | `FRAC_1_SQRT_2`（0.7071） | Log2     | 可     |

ラベルは既存の `filter_type` と同じ綴りを使う。`sc_q` は両方のモードに効く。`band_pass` にすると、指定帯域の大きさで全体の音量を下げる簡易ディエッサーになる。

**`compressor:character`** — `mewiness` を `hold`（表示名 `Hold`）、`paw_claw` を `punch`（表示名 `Punch`）へ改名する。範囲・既定値・計算式は変えない。

- `hold`：しきい値を下回った後も圧縮をどれだけ深く残すか。上げるほど残響や余韻が抑えられる
- `punch`：正の値で速い立ち上がりを通し、負の値で抑える。`hold` が 100% に近いほど効きは小さい

**`clipper`** — `clip_mode` を次の 2 つに置き換える。

| ID            | 表示名      | 選択肢                                | 既定値   | 自動化 |
| ------------- | ----------- | ------------------------------------- | -------- | ------ |
| `output_mode` | Output Mode | `normal`, `gain_matched`, `overshoot` | `normal` | 不可   |
| `stages`      | Stages      | `"1"` 〜 `"6"`（値 1.0 〜 6.0）       | `"1"`    | 不可   |

**`reverb:ambient`** — 並びは `pre_delay_ms`, `decay`, `freeze`, `brightness`, `detune`, `lofi`, `size`, `hp_hz`, `lp_hz`, `mix`, `output_db`。

| ID       | 表示名 | 範囲       | 既定値  | 自動化 | 置き換える旧 ID |
| -------- | ------ | ---------- | ------- | ------ | --------------- |
| `decay`  | Decay  | 0 〜 100 % | 50      | 可     | `replace`       |
| `freeze` | Freeze | 真偽値     | `false` | 可     | （新規）        |
| `lofi`   | Lo-Fi  | 0 〜 100 % | 0       | 可     | `derez`         |
| `size`   | Size   | 0 〜 100 % | 80      | 可     | `bigness`       |

### 2.3 追加するパラメータ

数値のカーブは、表で `Log2` と書いたもの以外 `Linear` とする。`output_db` はすべて −24 〜 24 dB、既定 0、自動化可。

**`gate`**（上から順）

| ID              | 表示名              | 範囲                     | 既定値          | カーブ | 自動化 |
| --------------- | ------------------- | ------------------------ | --------------- | ------ | ------ |
| `threshold_db`  | Threshold           | −80 〜 0 dB              | −40             |        | 可     |
| `hysteresis_db` | Hysteresis          | 0 〜 24 dB               | 6               |        | 可     |
| `range_db`      | Range               | 0 〜 80 dB               | 80              |        | 可     |
| `ratio`         | Ratio               | 1 〜 20                  | 10              | Log2   | 可     |
| `attack_ms`     | Attack              | 0.05 〜 100 ms           | 1               | Log2   | 可     |
| `hold_ms`       | Hold                | 0 〜 500 ms              | 50              |        | 可     |
| `release_ms`    | Release             | 5 〜 4000 ms             | 150             | Log2   | 可     |
| `sc_mode`       | Sidechain Filter    | `high_pass`, `band_pass` | `high_pass`     |        | 不可   |
| `sc_freq_hz`    | Sidechain Frequency | 20 〜 16000 Hz           | 20              | Log2   | 可     |
| `sc_q`          | Sidechain Q         | 0.2 〜 16                | `FRAC_1_SQRT_2` | Log2   | 可     |
| `output_db`     | Output              |                          |                 |        |        |

`range_db` は閉じたときの最大減衰量で、0 なら何も起こらない。原音の混ぜ具合は `range_db` で決まるので `mix` は持たない。

**`limiter`**

| ID           | 表示名  | 範囲          | 既定値 | カーブ | 自動化 |
| ------------ | ------- | ------------- | ------ | ------ | ------ |
| `boost_db`   | Boost   | 0 〜 24 dB    | 0      |        | 可     |
| `ceiling_db` | Ceiling | −12 〜 0 dB   | −1     |        | 可     |
| `release_ms` | Release | 10 〜 1000 ms | 100    | Log2   | 可     |

天井の保証を崩すため `mix` と `output_db` は持たない。

**`tremolo`**

| ID                 | 表示名        | 範囲                 | 既定値  | カーブ | 自動化 |
| ------------------ | ------------- | -------------------- | ------- | ------ | ------ |
| `sync`             | Sync          | 真偽値               | `false` |        | 不可   |
| `rate_hz`          | Rate          | 0.05 〜 20 Hz        | 4       | Log2   | 可     |
| `note_division`    | Note Division | `LFO_NOTE_DIVISIONS` | `1/8`   |        | 不可   |
| `depth`            | Depth         | 0 〜 100 %           | 50      |        | 可     |
| `stereo_phase_deg` | Stereo Phase  | 0 〜 180 度          | 0       |        | 可     |
| `output_db`        | Output        |                      |         |        |        |

左右の位相差が 0 度なら音量の揺れ、180 度なら左右の往復になる。

**`reverb:room`**

| ID             | 表示名      | 範囲            | 既定値 | カーブ | 自動化 |
| -------------- | ----------- | --------------- | ------ | ------ | ------ |
| `pre_delay_ms` | Pre-Delay   | 0 〜 250 ms     | 0      |        | 可     |
| `decay`        | Decay       | 0 〜 100 %      | 30     |        | 可     |
| `damping`      | Damping     | 0 〜 100 %      | 40     |        | 可     |
| `distance`     | Distance    | 0 〜 100 %      | 40     |        | 不可   |
| `early_level`  | Early Level | 0 〜 100 %      | 50     |        | 可     |
| `hp_hz`        | HPF         | 20 〜 2000 Hz   | 100    | Log2   | 可     |
| `lp_hz`        | LPF         | 500 〜 20000 Hz | 12000  | Log2   | 可     |
| `mix`          | Mix         | 0 〜 100 %      | 20     |        | 可     |
| `output_db`    | Output      |                 |        |        |        |

---

## 3. 音声処理（`native/audio-engine/src/effects/`）

すべて `f64` 状態・32 サンプルの制御グリッド・ブロック長に依存しない出力という既存の規則に従う。以下、`fs` はサンプルレートを表す。

### 3.1 共通部品（`InternalDspPrimitives.h`）

- `SidechainFilter` を追加し、`CompressorProcessor` と `GateProcessor` が使う。`SvfStage` 1 段と周波数・Q の `ParameterSmoother`（どちらも対数領域）を持つ。`beginSegment` で `makeHighPass` または `makeBandPass` の係数を求め、`SvfStage::moveTo` で 1 グリッドかけて移す。モードの切り替えも同じ係数の移動で行う。
- `TempoSyncedLfo` に `double cyclePosition(int channel) const noexcept` を加える。位相に右チャンネルの位相差を足した 0 以上 1 未満の値を返し、`value(channel)` もこの関数を使う。

### 3.2 `gate`（`GateProcessor.{h,cpp}`）

検出信号は、外部 Sidechain が接続されていればそれを、なければ入力を使う。`SidechainFilter` を通し、左右の絶対値の大きい方を `peak` とする。

1. 検出レベル：`peak` が現在値以上なら即座に追従し、下回れば時定数 10 ms で下がる。dB に直し、下限を −200 dB とする
2. 開閉：閉のとき、レベルが `threshold_db` 以上なら開く。開のとき、レベルが `threshold_db − hysteresis_db` を下回ったサンプルを数え、`round(hold_ms·fs/1000)` を超えたら閉じる。下回らないサンプルが来たら数え直す
3. 目標ゲイン：開なら 0 dB、閉なら `max(−range_db, min(0, (level − threshold_db)·(ratio − 1)))`
4. 平滑化：目標が現在値より大きいときは、振幅領域の 1 次遅れを `attack_ms` の時定数で掛ける。小さいときは、dB 領域の 1 次遅れを `release_ms` の時定数で掛ける。開くときを振幅領域にするのは、深く閉じた状態からでも `attack_ms` の間に音の頭が立ち上がるようにするためである

左右には同じゲインを掛ける。`reset()` は閉の状態とし、ゲインを `−range_db` に置く。ゲインリダクションは平滑化後の値を報告する。`latencySamples()` と `tailSamples()` は 0。`advanceSilence(n)` は、無音 `n` サンプルを `process` へ渡したときと同じスカラー状態になるよう、検出・開閉・平滑化を 1 サンプルずつ進める。

### 3.3 `limiter`（`LimiterProcessor.{h,cpp}`）

音声経路はオーバーサンプルせず、遅延とゲインの乗算だけを行う。オーバーサンプルはピークの検出だけに使う。天井に触れない間は、遅れただけの入力がそのまま出る。

| `fs`                     | 検出倍率 `F` |
| ------------------------ | ------------ |
| 96 kHz 未満              | 8            |
| 96 kHz 以上 192 kHz 未満 | 4            |
| 192 kHz 以上             | 2            |

補間は、どのサンプルレートでも位相あたり 32 タップの Hann 窓付き sinc で行い、遅れ `D` は 16 サンプルとする。位相 `f = 1..F−1`、タップ `k = 0..31` の係数は、`d = k − 16 + f/F` として `0.5(1 + cos(πd/16))·sin(πd)/(πd)` で、位相ごとに係数の和が 1 になるよう割る。位相 `f` の出力は、入力位置 `n − D + f/F` の値になる。検出倍率とタップ数は、20 kHz までの信号のピークを天井の余裕の範囲で捉えられる値である。

1. `boost_db` を掛けた入力を `x` とする
2. 各サンプル区間 `[p, p+1]` の補間値と両端の実サンプルの最大絶対値から、必要ゲイン `min(1, c / peak)` を求める。`c = 10^((ceiling_db − 0.1)/20)`。位相 1 以降の補間値は `p` と `p+1` の両方に効かせる
3. 左右の小さい方を採る
4. `L = round(0.005·fs)` とし、直近 `L + 1` サンプルの最小値を固定長の単調キューで求める
5. 最小値が現在の包絡以下なら即座に下げ、上回れば `release_ms` の時定数で戻す。目標との差が `1e−9` 以下なら目標値に揃える
6. 包絡の直近 `L + 1` サンプルの平均をゲインとし、`L + D` サンプル遅らせた `x` に掛ける

0.1 dB の余裕は、補間の誤差と、ゲインが動くことで生じる補間値の超過を収めるためのもので、`ceiling_db` の説明には出さない。出力の後ろにクリップ処理は置かない。

`latencySamples()` は `L + D`（48 kHz で 256、96 kHz で 496、192 kHz で 976）で固定し、`tailSamples()` も同じ値とする。`hasPendingActivity()` は、絶対値 `1e−6` を超える入力から `L + D` サンプル以内なら真とする。ゲインリダクションは手順 6 のゲインを dB で報告する。

### 3.4 `tremolo`（`TremoloProcessor.{h,cpp}`）

`gain = 1 − depth·(0.5 − 0.5·cos(2π·p))`。`p` は `cyclePosition(channel)`、`depth` は 0 〜 1。周期の先頭で音量が最大になる。

同期・再生位置への追従は `PhaserProcessor` と同じ `TempoSyncedLfo` の使い方とし、`snapped()` のときは直前のゲインから新しいゲインへ 5 ms の直線で移る。`latencySamples()` と `tailSamples()` は 0。

### 3.5 `reverb:room`（`airwindows/RoomReverbProcessor.{h,cpp}`）

Airwindows `kWoodRoom`（MIT）の初期反射と 6×6 の残響網を原典とする。プリディレイ・フィルター・ミックス・出力は `ReverbWrapper` を使う。原典の帯域フィルター段、ディザ、非正規化数対策の乱数は移さない。

**残響網の速度**：常に元のサンプルレートで動かす。間引くと高い音が折り返し、復元で本来ない高音が加わるためである。遅延長は `max(1, round(原典長·fs/22050))` とし、サンプルレートによらず同じ秒数にする。

**初期反射**：3×3 の遅延 3 段。長さは次の表 `EARLY` の `start + off[i]` 番目を使う。`start = int(distance·27)`（`distance` は 0 〜 1）、`off = {3,7,8,2,4,6,0,1,5}`。

```text
EARLY = 0,3,8,11,12,15,27,30,30,33,68,96,100,109,154,169,169,173,
        188,238,243,291,296,339,372,411,465,499,573,574,581,598,655,685,831,832
```

- 段 `s`、線 `j` の要素番号は、左が `3s + j`、右が `3j + (2 − s)`
- 段の間は `h[i]·3 − 2·Σh`、最終段の先頭の線に同じ混合をした値へ `−0.0625` を掛けて初期反射 `er` とする
- 後段の入力は `in − er`
- `distance` が変わったら、もう一方の遅延網を消去して新しい長さで動かし、その網が満ちるまで待ってから、100 ms の直線で `er` を入れ替える。途中で再び変わった場合は、完了後に最新の値へもう一度入れ替える

**後部残響**：6 線 6 段。

```text
T0 = 154,832,109,685,33,12, 27,30,339,499,296,169, 169,831,15,411,238,68,
     0,8,655,581,465,173, 3,96,573,243,30,188, 291,11,372,574,100,598
```

- 要素番号は、左が `6s + j`、右が `6j + (5 − s)`
- 段の間は `h[i]·3 − Σh`
- 先頭段の線 `j` へ、反対チャンネルの帰還 `feedback[(j + 1) mod 6]·g` を加える。`g = (1 − (1 − decay)^1.618033988749895)·0.00130208333333`
- 帰還は 1 次の低域通過を通す。遮断周波数は `20000·(1000/20000)^damping` Hz。`damping` が 0 のときは通さない
- 帰還と網の出力には、最終段にも段の間と同じ混合をした値を使う。網の出力は `先頭の線/512·0.5 + er·early_level²`

**出力の大きさ**：網の出力に `−0.6045` を掛ける。既定値での 200 Hz 〜 5 kHz の Wet の電力を入力と同じにする値である。

`latencySamples()` は 0、`tailSamples()` は 2 秒。`hasPendingActivity()` は、最後に `1e−6` を超える書き込みがあったサンプルから最長の遅延長以内なら真とする。無音時の扱いは `PlateReverbProcessor` と同じにする。

残響時間の目安（`damping` 40%、44.1 〜 192 kHz で共通）：

| `decay` | 0 %    | 30 %   | 50 %   | 70 %  | 100 % |
| ------- | ------ | ------ | ------ | ----- | ----- |
| RT60    | 0.17 s | 0.54 s | 1.02 s | 2.2 s | 8.5 s |

### 3.6 `reverb:ambient` の変更

- **減衰**：ループゲイン `g = (0.5 + 0.475·decay)·(1 − f) + f`。`f` は `freeze` を 15 ms の `Crossfade` にした値。`regen = 0.125·g`、`attenuate = (1 − g)·1.333`。`decay` が 100% でも入力は入り、`freeze` の間だけ入力を止めて残響を保持する。最初から `freeze` を入れると、保持する残響がないので Wet は無音になる
- **Lo-Fi**：目標速度を `22050·2^(−5·lofi)`、`N = max(2, round(fs/目標速度))` とする。`bezCycle` の加算は整数カウンタ `k = 0..N−1` に替え、`N` サンプルごとに段を進める。入力の係数は `2/N`、復元の位置は `k/N`
- **大きさ**：遅延長は `max(1, int(原典長·(1.77·size + 0.1)·(fs/N)/22050))`。`lofi` を動かしても残響の長さは変わらない
- `kCombCapacities` は表をやめ、`int(原典長·1.87·1.25) + 2` で求める

### 3.7 `clipper`（`ClipperProcessor.{h,cpp}`）

超えた分だけを高いサンプルレートで求めて入力から引くハードクリッパーとする。引く側だけがフィルターを通るので、クリップしない入力は遅れるだけで変わらない。

1. 入力に `drive = ((G − 1)/stages + 1)^stages` を掛ける。`G` は `boost_db` のゲイン。等しいゲインの段でクリップを繰り返すことは、合計のゲインで 1 回クリップすることと同じになる
2. サンプルレートを上げる。96 kHz 未満は 8 倍、192 kHz 未満は 4 倍、それ以上は 2 倍。まず 2 倍に上げ（前後 32 サンプル）、残りをその後で上げる（2 倍のレートで前後 8 サンプル）。どちらも 4 項 Blackman-Harris 窓の sinc とする
3. 超えた分 `sign(x)·max(0, |x| − 1)` を、隣り合う 2 点を結ぶ直線上の平均で求める。上げたレートでも折り返す高調波を抑えるためで、半サンプルの遅れは戻す側のフィルターで打ち消す
4. 同じ長さのフィルターで元のレートへ戻し、72 サンプル遅らせた入力から引く
5. 帯域を絞った波形は角が天井を超えるため、真のピークを `TruePeakDetector` で測り、`L = round(0.001·fs)` サンプル先読みしたゲインで天井に収める。ゲインは直近 `L + 1` サンプルの最小値を、合わせて `L` サンプルの 2 段の平均でならす

`TruePeakDetector` は `3.3` の検出と同じもので、両者で共有する。

- `normal` はクリップした音に `ceiling` を掛ける。`gain_matched` はさらに `drive` で割る。`overshoot` は `normal` で引く分に `ceiling` を掛けて出し、`stages` の影響も同じように受ける
- `boost_db` と `stages` は `drive` の dB 値、`output_mode` は出力の比率として平滑化する
- `latencySamples()` と `tailSamples()` は `72 + 16 + L`（48 kHz で 136、96 kHz で 184、192 kHz で 280）

### 3.8 接続

- `InternalEffectRegistry.cpp` の 2 つの `switch` に新しい種別とモードを加える
- `InternalEffectRuntime::reportsGainReduction()` は `specification->reportsGainReduction` を返す
- `contract/ExecutionGraphDecoder.h` の `projectCompressorMode`・`projectReverbMode` は全モードを列挙する `switch`、`projectInternalEffectType` は全種別を列挙する `if constexpr` とし、最後の `else` は `static_assert` で未対応の型をコンパイルエラーにする
- 新しいソースを `CMakeLists.txt` の本体とテストの一覧へ加える

---

## 4. リアルタイム出力

### 4.1 処理順（`pipeline/AudioRenderPipeline.cpp`）

```text
タイムライン → メトロノーム → 試聴 → プラグイン試聴 → Master Gain → リグ → フェードイン → 検査 → 出力
```

`DCBlocker`、`juce::dsp::Limiter`、0.98 の上限処理、非有限値の 0 置換を削除する。`DCBlocker` は書き出しに無く、20 Hz を約 0.6 dB 下げるため、残すと再生と書き出しが食い違う。直流を除きたい曲は `eq` の HPF を使う。

`AudioSafetyDsp.h` に残る `FeedbackDetector` は `FeedbackDetector.h` へ改名し、テストも `FeedbackDetectorTest.cpp` へ改名する。

### 4.2 緊急停止

`MuteReason` に `OutputOverload = 1u << 4` を加える。フェードを掛けた後の出力全チャンネルを 1 回走査し、次の値を求める。

| 値                | 数え方                                     |
| ----------------- | ------------------------------------------ |
| `outputPeak` ほか | 有限なサンプルの最大絶対値（全体・左・右） |
| `clippedSamples`  | 絶対値が 1.0 を超えた有限なサンプル数      |
| `invalidSamples`  | 非有限なサンプル数                         |

`invalidSamples > 0`、または最大絶対値が `7.9432823f`（+18 dBFS）を超えたら、次の順で止める。

1. 走査した値を `audioMetrics.recordBlock(...)` へ記録する
2. 出力を全チャンネル 0 にする
3. `OutputOverload` を立て、`resetGainOnNextCallback` を真にする
4. 試聴とタイムラインのパニックを、フィードバック検知と同じ手順で行う

遅延補正の線に残った非有限値が解除後に再び出ないよう、タイムラインのパニックは再生の遅延線も消去する。3 と 4 はフィードバック検知の分岐と共通の非公開関数 `tripProtection(MuteReason)` にまとめる。プラグイン試聴とリグは、ミュート中は処理されないので、ここでは触らず解除時に初期化する。

`AudioMetrics::recordSilencedBlock` は出力ピークを 0 に戻さない。止めた瞬間のピークを、次のメーター送信まで残すためである。

`AudioMetrics` から `preLimiterPeak` と `limiterGainReductionDb` を削除し、`hardClipSamples` を `clippedSamples` に改名する。`recordBlock` の引数は `(projectEpoch, inputPeak, outputPeak, outputPeakLeft, outputPeakRight, clippedSamples, invalidSamples)` とする。

### 4.3 解除

命令は引数なしの `resetOutputOverload` とする。立てるのは音声スレッドだけなので、外から有効化する経路は作らない。

`AudioCommandDispatcher` の処理順：

1. `ensureSafeUnmute(MuteReason::OutputOverload, responder, "audio.outputOverload")`。適用を待てなければ既存の `timeout` エラーを返し、ミュートを保つ
2. `juce::MessageManager::callSync` で、`TimelineEngine::resetPluginDevices()`、`RigEngine::resetDevices()`、`PluginAudition::resetDevice()` を呼ぶ。`callSync` が失敗したら、コード `audio.resetUnavailable`、文言 `The audio devices could not be reset; the mute remains on.` を返し、ミュートを保つ
3. `AudioRenderPipeline::clearOutputOverload()` で `OutputOverload` だけを下ろす
4. `audioStatus` を返す

`OutputOverload` が立っていなければ、音声スレッドがデバイスを処理しているので、手順 1〜3 を行わず状態だけを返す。

`RigEngine::resetDevices()` は公開中のチェーンを、`PluginAudition::resetDevice()` は設置中のラックを `Use` で保持して `reset()` する。どちらも無ければ何もしない。手順 1 の完了後は、`OutputOverload` が立っている限り音声スレッドがこれらを処理しないので、初期化と競合しない。

原因が残っていれば、解除後に再び止まる。

### 4.4 状態の文言

| 条件                          | `AudioStatus.message`                                                                                |
| ----------------------------- | ---------------------------------------------------------------------------------------------------- |
| `OutputOverload` が立っている | `Output exceeded +18 dBFS or was not a finite number; it stays muted until the protection is reset.` |
| 正常                          | `Native audio is ready.`                                                                             |

デバイス障害の文言を最優先とし、`OutputOverload`、その他のミュートの順に判定する。`audio/commands.rs` の解除時の文言 `User mute was released through the safety limiter.` は `User mute was released.` に改める。

---

## 5. 書き出しと版の試聴

### 5.1 ネイティブ（`render/OfflineRenderer.cpp`）

書き込む範囲のサンプルを書き込み前に走査し、同時に `output.peak` を求める。非有限値があれば、次の文言で失敗させる。既存の `Outputs` の後始末により、途中のファイルは残らない。

```text
Offline Render produced a non-finite sample at <秒、小数 3 桁> s: <出力先の絶対パス>
```

秒は書き出し範囲の先頭からの位置とする。0 dBFS を超える値は、そのまま 32-bit float で書く。

### 5.2 Rust（`crates/riffra-runtime/src/render/`）

- `mastering::master()` と `mastering/dsp.rs`、`master()` だけが使う型・関数・テストを削除する。これにより呼び出し元が無くなる `analysis/measurement.rs` の関数・型も削除する。残る `measure_output` は `render/measurement.rs` へ移し、`mastering.rs` を無くす
- `PlanOutput` から `mastering` を削除する。`render_plan_output` の戻り値は警告の `Vec<String>` だけにする
- `measure_output(path, sample_rate, target, section_plan, cancelled)` は 測定値・`Option<Box<MasteringReport>>`・警告を持つ `MeasuredOutput` を返す。目標があり、測定できたときだけ `MasteringReport` を作る
- `MasteringReport` は `target` と `deviation` だけにする
- 目標があっても、無音のように測定できないときは失敗させず、警告 `loudness target could not be checked: <理由>` を足す
- 目標との差の警告 3 種は文言・しきい値とも変えない。`true peak measurement required output gain correction` は削除する
- `normalize` は目標の有無と関係なく、指定どおりに実行する。`normalize` と `normalized` を目標の有無で打ち消す条件を外す
- 版の試聴（`render/audition.rs`）は、目標を参照せずレンダー結果をそのまま使う

`meta.master` と `settings.mixdown.mastering` は、完成した音と比べる目標値になる。文法・フィールド名・検証は変えない。目標の音量にしたい曲は、マスターに `limiter` を置いて `boost_db` で決める。

---

## 6. 契約・命令・画面

### 6.1 契約

- `kSidecarProtocolVersion` と `SIDECAR_PROTOCOL_VERSION` を 7 にする
- `limiterCeiling`、`preLimiterPeak`、`limiterGainReductionDb` を、`ready`・`audioStatus`・`audioMeters`・`probe` の型から削除する
- `hardClipSamples` を `clippedSamples` に改名する
- `LifecycleCommand::ResetOutputOverload`（ワイヤー名 `resetOutputOverload`、payload なし）を加え、フィクスチャ `contracts/sidecar/commands/resetOutputOverload.json` を置く
- `audio/protocol.rs` の `output_peak.clamp(0.0, 1.0)` は、状態・メーターとも `output_peak.max(0.0)` にする
- 同ファイルの未知のミュート理由を確かめるテストは、値を `16` から `32` に変える

### 6.2 Control / CLI / MCP

- `crates/riffra-api/src/table.rs`：`OutputOverloadReset = "audio.output-overload.reset" (EmptyParams) -> AudioStatus, project;`
- `AudioDiagnosticsMute` に `output_overload: bool`（ビット 16）を加える
- `AudioDiagnosticsOutput` と `AudioDiagnostics` は `clipped_samples` を持ち、リミッターの 2 項目を持たない
- CLI の診断表示は、Safety に `Output Overload`、Output に `Clipped Samples` を出し、`Pre-Limiter Peak`・`Limiter Reduction`・`Hard Clips` を削除する
- MCP `audio_safety` に `action("output_overload_reset", "audio.output-overload.reset")` を加え、説明を `Engage emergency mute, or reset feedback or output overload protection.` にする
- CLI に `riffra audio reset-output-overload` を加える
- `--normalize` のヘルプは `applies peak normalization to 0.98 of full scale` とする

### 6.3 Desktop

| ファイル                       | 変更                                                                                                                                                                                                                                                              |
| ------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `model/native-effects.ts`      | `NATIVE_EFFECTS` へ `Gate`・`Limiter`（`Compressor` の次）と `Tremolo`（`Flanger` の次）、`reverb` のモードへ `room`（`plate` と `ambient` の間）を加える                                                                                                         |
| `model/audio-status.ts`        | `OUTPUT_OVERLOAD_MUTE = 1 << 4` と `isOutputOverloadActive(audio)` を加える                                                                                                                                                                                       |
| `app/layout/GlobalControlBar`  | `isOutputOverloadActive` のとき、`Reset overload` ボタン（`aria-label` は `Reset output overload protection`）を出す。フィードバックの解除ボタンとは独立に表示する。幅が足りないときは、入出力メーター、Master の音量の順に隠し、解除ボタンと他の操作部を重ねない |
| `session/runtime.ts`           | 出力過大による停止が始まったとき、見出し `Output overload` と停止文言で通知する                                                                                                                                                                                   |
| `session/commands/actions.ts`  | `resetOutputOverload` を加える。失敗時の見出しは `Overload reset failed`                                                                                                                                                                                          |
| `MixerMasterChannelStrip.tsx`  | `PRE`・`GR` の 2 行を `PEAK` の 1 行（`outputPeak`）にする。警告は `CLIP`（`clippedSamples` の増加）、`FEEDBACK`、`OVERLOAD` の 3 種とする                                                                                                                        |
| `AudioMonitor.tsx`             | 出力バーの上限は `Meter` が止める。自身の幅に応じて表示する項目を決める                                                                                                                                                                                           |
| `session/audio-meters.ts` ほか | 削除・改名した項目に追従する。`audio-meters.ts` の比較関数も同じ項目にする                                                                                                                                                                                        |
| `MixdownDialog.tsx`            | 見出しを `Loudness Target`、説明を `The finished file is measured against this target. The audio is not changed; use a Limiter on the Master to set the level.` にする。Stem の説明から `loudness mastering` を外し、ゲイン補正の表示を削除する                   |
| `change-label.ts`              | `mastering` の表示名を `Loudness target` にする                                                                                                                                                                                                                   |

ゲインリダクションは `audio.status` の `internalEffectMeters` に載る。新しい表示部品は作らない。

---

## 7. テスト

既存テストは、改名と削除に合わせて直す。削除した機能が無いことを確かめるテストは書かない。

| 対象                           | 確かめること                                                                                                                                                                                                                                        |
| ------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `internal.rs` の既存テスト     | 並び、範囲、種別の解析、Sidechain 対応を新しいカタログに合わせる                                                                                                                                                                                    |
| `InternalEffectSmokeTest`      | 新しい 4 エントリを通す。`audibleChange` は `gate: threshold_db 0`、`limiter: boost_db 12`、`tremolo: depth 100`、`reverb:room: decay 90`、`reverb:ambient: size 20`。`reverb` は 3 モードを列挙する                                                |
| `GateProcessorTest`            | しきい値の間で開閉を繰り返さない。`hold_ms` の間は開いたまま。閉時の減衰が `range_db` を超えない。外部 Sidechain で開く。全閉から `attack_ms` で 63% まで開く。`advanceSilence` と無音処理の後の出力が一致する                                      |
| `LimiterProcessorTest`         | 44.1・48・96・192 kHz で、`fs/4` の 45 度ずれ正弦波、可聴帯域の雑音、同じ正弦波の短いバースト、矩形波を +12 dB で入れ、リミッターの検出とは別の 16 倍・128 タップの補間で測ったピークが `ceiling_db` 以下。天井未満の入力は遅延だけ。左右の比を保つ |
| `TremoloProcessorTest`         | 周期の先頭で最大。位相差 180 度で左右のゲインの和が一定。テンポ同期で拍に合う                                                                                                                                                                       |
| `RoomReverbProcessorTest`      | 48 kHz と 96 kHz の RT60 の差が 5% 以内、200 Hz 〜 5 kHz の Wet の電力差が 0.5 dB 以内。`decay` と `damping` が名前どおりに働く。`decay` 100% で発散しない。10 kHz の音に別の周波数が混ざらない                                                     |
| `AmbientReverbProcessorTest`   | `freeze` 中は 5 秒後も Wet の RMS が ±1 dB。`decay` 100% でも新しい入力が残響に入る。`lofi` を 0 から 50% にしても RT60 の差が 10% 以内。5 kHz の音の復元のイメージが 40 dB 以上低い                                                                |
| `ClipperProcessorTest`         | 全サンプルレートで天井を超えない。クリップしない入力は遅延だけ。9 kHz の音を 6 段でクリップしても、3 kHz への折り返しが 60 dB 以上低い。`gain_matched` が全段数で小信号のゲインを 1 に保つ。`overshoot` に直流が無い。切り替えでクリック音が出ない  |
| `CompressorProcessorTest`      | `band_pass` で、指定帯域の音だけが圧縮を起こす                                                                                                                                                                                                      |
| `AudioRenderPipelineTest`      | 0 dBFS を超え +18 dBFS 以下の値がそのまま出る。+18 dBFS 超と非有限値で、そのブロックから無音になりビットが立つ。止めたブロックのピークと個数を読める                                                                                                |
| `AudioCommandDispatcherTest`   | `resetOutputOverload` が他のミュート理由を残し、初期化後に解除する。パニックを適用できなければミュートを保つ                                                                                                                                        |
| `OfflineRenderer` の既存テスト | 0 dBFS を超える値を保存する。非有限値で失敗し、ファイルが残らない                                                                                                                                                                                   |
| `render/measurement.rs`        | 目標があっても WAV のバイト列が変わらない。目標との差と警告を返す。無音では警告付きで成功する                                                                                                                                                       |
| Desktop                        | 解除ボタンの表示と命令。`Loudness Target` の表示。マスターの `OVERLOAD` 表示                                                                                                                                                                        |

マスタリングの反復・一時ファイル・キャンセルを確かめるテストは、対象とともに削除する。

---

## 8. 実施順序

次の順にコミットを分ける。

1. カタログと契約の種別追加、`ExecutionGraphDecoder` と Registry の網羅化、`reports_gain_reduction`
2. `SidechainFilter` と `compressor:clean`、`gate`
3. `limiter`
4. `TempoSyncedLfo::cyclePosition` と `tremolo`
5. `reverb:room`
6. `compressor:character`・`clipper`・`reverb:ambient` のパラメータの置き換え
7. リアルタイム出力の素通しと緊急停止、契約の版の更新、Control / CLI / MCP / Desktop の追従
8. 書き出しと版の試聴の自動マスタリングの削除
9. 文書とライセンス表記

生成物は、1・6・7・8 で次を実行してそろえる。

```bash
RIFFRA_UPDATE_INTERNAL_EFFECT_CATALOG=1 RIFFRA_UPDATE_CONTRACT_FIXTURES=1 npm run gen:types
npm run gen:contracts
```

### 8.1 文書

コードの表や式を書き写さず、利用者と実装者が判断に使う事実だけを現在形で書く。以前の仕様・変更の理由・差分は書かない。

| 文書                                     | 内容                                                                                                                  |
| ---------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `docs/score-yaml.md`                     | 7.4 の種別・モード一覧と例、9.1 の Sidechain 対応先（`compressor` と `gate`）、`meta.master` が比較用の目標であること |
| `docs/audio-engine.md`                   | 2.1 の図と Master / リグの行、8.2 の表に「出力過大」、9.3 を「測定と目標」に改めて自動補正の行を外す                  |
| `docs/data-model.md`・`docs/ipc.md`      | `mastering` の意味、`lifecycle` 命令への `resetOutputOverload` の追加、9.3 への参照名                                 |
| `native/audio-engine/README.md`          | 安全チェーンの説明、部品の表、診断項目                                                                                |
| `agents/skills/riffra-headless/SKILL.md` | 書き出しの目標値の読み方、目標に合わせる手順（`limiter` の `boost_db`）、停止時の解除操作                             |
| `README.md`・`AGENTS.md`                 | 内蔵エフェクトの種類数を 16 にし、README の一覧へ 3 種を加える                                                        |
| `THIRD_PARTY_NOTICES.md`                 | `reverb` のモードに `room`、取り込んだアルゴリズムに `kWoodRoom` を加え、`clipper` と `ADClip8` を外す                |

### 8.2 完了条件

- `npm run verify` と `npm run verify:cpp` が通る
- 次の検索が 0 件になる（`design/` は対象外）

```bash
git grep -nE 'mewiness|paw_claw|bigness|derez|sc_hpf_hz|clip_mode' -- . ':!design'
git grep -nE 'preLimiterPeak|pre_limiter_peak|limiterGainReduction|limiter_gain_reduction|limiterCeiling|limiter_ceiling|hardClipSamples|hard_clip_samples|DCBlocker|AudioSafetyDsp|truePeakCorrectionDb|true_peak_correction_db' -- . ':!design'
git grep -nE '"replace"' -- crates/riffra-core/src/domain/plugin native/audio-engine/src/effects
```

- 実アプリで、+18 dBFS を超える音を鳴らして出力が止まり、解除ボタンで復帰することを確かめる

---

## 9. 既存データの移行

移行用のスクリプトは一時的な道具であり、リポジトリに入れない。Score YAML と、データルート内の Project（`projects/*/revisions`、`session.json`）およびリグ（`rigs`）の JSON を、コメントと書式を保って書き換える。

### 9.1 変換規則

| 旧                     | 新                                                                                                                                                                                     |
| ---------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `sc_hpf_hz: v`         | `sc_freq_hz: v`。保存済み Project の自動化は 0..1 の値なので、`v·log2(25)/log2(800)` に直す                                                                                            |
| `mewiness`、`paw_claw` | `hold`、`punch`。値は同じ                                                                                                                                                              |
| `bigness`              | `size`。値は同じ                                                                                                                                                                       |
| `replace: r`           | `decay: min(100, (100 − r)/0.95)`。`r` が 0 なら `freeze: true` を加える                                                                                                               |
| `derez: d`             | 48 kHz での網の周期 `P = int(1/clamp(d/100/(48000/44100), 0.0005, 1)) + 1` から、`lofi: 100·clamp(log2(22050·P/48000)/5, 0, 1)`。`P` が 3 以上なら、残響の間隔を保つよう `size` も直す |
| `clip_mode`            | `normal`・`gain_matched` は同名の `output_mode`、`clip_only` は `overshoot`。`afterburner`・`explode`・`nuke`・`apocalypse`・`apotheosis` は `normal` と `stages` 2 〜 6               |

省略されたパラメータには何も書き足さない。フレーズの `replace` のような同名のキーは、エフェクトの種別を確かめて対象から外す。

### 9.2 手順

1. Host と Desktop をすべて止める
2. 引数に曲フォルダとデータルートを渡して試し実行し、変更ファイルと注意の一覧を確かめる。失敗が 1 件でもあれば、書き込む前に原因を直す
3. `--write --backup <対象の外のフォルダ>` を付けて実行する。元のファイルは絶対パスの構造のまま写される
4. もう一度試し実行し、`0 changed` と `0 failed` になることを確かめる
5. 新しい CLI で、変更した Score をすべて `score validate` にかけ、Project とリグを開く
6. 戻す場合は、バックアップを元の場所へ上書きする

### 9.3 人が判断する項目

スクリプトは次の箇所を知らせるだけで、書き換えない。

- **`meta.master` があり、マスターに内蔵 `limiter` が無い曲**：書き出しの音量が目標へ自動で合わなくなる。仕上げ直す曲は一度書き出し、マスターの最後に `limiter` を置いて、`boost_db` を「目標 LUFS − 測定 LUFS」、`ceiling_db` を `max_true_peak_db` にする。もう一度書き出し、差が 0.5 LUFS を超えていれば `boost_db` にその差を足す
- **`replace` の自動化に 0% の点がある曲**：残響を保持したい区間に `freeze` のレーンを加える
- **`clip_mode: clip_only` を使う曲**：差分に符号が付き、音が変わる

このほか、`reverb:ambient` は 48 kHz で残響の間隔が約 9% 長くなり、`clipper` は高い音のにごりが減る。角の立つ音では、天井を守る分だけ音量がわずかに下がる。最終段のリミッターや 0.98 の上限に触れていた曲は、その加工が外れた音になる。
