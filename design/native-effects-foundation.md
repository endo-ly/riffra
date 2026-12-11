# ネイティブエフェクト基盤と基礎 DSP（EQ / Compressor / Utility）設計書

Riffra の音声エンジン（C++20 / JUCE 9）にネイティブエフェクト基盤を導入し、基礎 3 機能（`eq`・`compressor` の `clean` モード・`utility`）を正準モデル・`score.yaml`・実行グラフ・音声エンジン・GUI まで一貫して使えるようにする設計書。上位の構成方針は [sound-design-effects-map.md](sound-design-effects-map.md) を正本とする。

---

## 1. 目的と品質基準

外部 VST3 の非線形正規化値や state 依存を排し、`score.yaml`・CLI・MCP・GUI から物理単位（Hz / dB / ms / %）で高精度に制御できるネイティブエフェクト基盤を確立する。

音質・実行面では以下を必須基準とする：

- **内部演算精度**：オーディオバッファは 32-bit float、全フィルター状態（係数・遅延器）は **64-bit float（`double`）** とする。
- **ヘッドルーム**：エフェクト間でハードクリップを行わず float ヘッドルームを保つ。
- **時間軸の滑らかさ**：手動変更・GUI ドラッグ・`step` オートメーション・バイパス切替・離散切替にはクリック防止（指数スムージング：時定数 $\tau = 5\text{ ms}$・15 ms で 95% 到達、または 15 ms 線形クロスフェード）を適用する。連続 `linear` オートメーションは固定制御グリッド（32 サンプル）上で補間値を直接追い、遅れを入れない。
- **ステレオ整合性**：ダイナミクス処理は L/R ステレオリンクとし、低域モノ化は Mid 成分の位相を一切変えない Side 専用ハイパス方式を採る。
- **決定論**：44.1 kHz〜192 kHz の任意サンプルレートに対応し、同一サンプルレート・同一入力・同一設定ではブロックサイズやリアルタイム／オフラインの別によらず一致した出力を返す。

---

## 2. ドメインモデルとパラメータ契約（`riffra-core`）

### 2.1 `EffectDevice` の拡張とスキーマ更新

`TrackInstrument` / `TrackInstrumentSource`（`crates/riffra-core/src/domain/instrument/mod.rs`）と対称に、`EffectDevice`（`crates/riffra-core/src/domain/plugin/mod.rs`）を判別共用体へ置き換える。

```rust
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EffectDevice {
    pub id: String,
    pub name: String,
    pub bypassed: bool,
    pub source: EffectDeviceSource,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", deny_unknown_fields, rename_all = "camelCase")]
#[ts(rename_all_fields = "camelCase")]
pub enum EffectDeviceSource {
    Internal(InternalEffect),
    Vst3(Vst3Plugin),
}

/// カタログのキーとなるエフェクト種別（モードを持つエフェクトはモードまで含めて識別する）
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(tag = "kind", content = "mode", rename_all = "snake_case")]
pub enum InternalEffectType {
    Eq,
    Compressor(CompressorMode),
    Utility,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CompressorMode {
    Clean,
}

/// 正準状態に永続化する物理パラメータ値（離散値は index ではなくラベル文字列で保存する）
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS, schemars::JsonSchema)]
#[serde(untagged)]
pub enum InternalParamValue {
    Number(f64),
    Bool(bool),
    Choice(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InternalEffect {
    pub effect_type: InternalEffectType,
    /// 安定パラメータ ID → 物理値（省略された項目はカタログ既定値）
    pub params: BTreeMap<String, InternalParamValue>,
}
```

- **モードとカタログキーの設計**：モードごとにパラメータ集合が異なるため、`mode` は離散パラメータではなく `InternalEffectType` に含める。モード変更時は C++ 側で Processor インスタンスを差し替え、パラメータを新モードの既定値へ初期化し、新モードに存在しないパラメータを指すオートメーションレーンは検証エラーとする。
- **永続化スキーマ**：`EffectDevice.plugin` を `EffectDevice.source` へ置き換えるため、`DOCUMENT_SCHEMA_VERSION`（`crates/riffra-core/src/domain/session/document.rs`）を `4` → `5` へ引き上げ、Rig 保存形式（`rigs/rig-*.json`）も同じ型へ移行する。旧スキーマ文書はバージョン不一致として拒否する。
- **`DeviceRef` の明確化**：`DeviceRef::plugin()` の `None` が「内蔵音源」と「内蔵エフェクト」を混同しないよう、`DeviceRef` に判別アクセスを設け、`session/adapter/devices.rs` 等の既存呼び出し箇所をすべて洗い直す。
- **共通編集規則**：追加・削除・並べ替え・バイパス・上限（`MAX_CHANNEL_EFFECTS = 256`）は既存のドメイン関数を Track / Bus / Master / Rig で共有する。

### 2.2 パラメータカタログと単一正本化

`riffra-core` に `InternalEffectCatalog`（`InternalEffectType` ごとの静的テーブル）を定義し、パラメータ契約の唯一の正本とする。C++ 側の `native/audio-engine/src/effects/InternalEffectCatalog.h` は **Rust カタログから自動生成**し、`cargo test` 内の鮮度検証テストで Rust / C++ 間の定義ズレを機械的に防止する。

各パラメータ記述子（`InternalParameterSpec`）は以下を持つ：

- `id: &'static str`（永続契約となる安定 `snake_case` ID）
- `name: &'static str`（表示名）
- `unit: ParameterUnit`（`Hz` / `Db` / `Ms` / `Percent` / `Ratio` / `Q` / `Discrete` / `Bool`）
- `min: f64`, `max: f64`, `default: InternalParamValue`
- `curve: ParameterCurve`（`Linear` / `Log2` / `Discrete`）
- `choices: &'static [&'static str]`（`Discrete` 時の許可ラベル。ラベルの削除・改名は行わず、拡張は追加のみとする）
- `automatable: bool`

正規化変換（`AutomationLane` の `DeviceParameter` が持つ `0.0..=1.0` との相互変換）：

- `Linear`：`norm = (v - min) / (max - min)`、`v = min + norm * (max - min)`
- `Log2`（全 `Hz`・`Q`・`Ratio`・`ms` パラメータ）：`norm = log2(v / min) / log2(max / min)`、`v = min * 2^(norm * log2(max / min))`
- `Discrete`（要素数 $N \ge 2$）：`norm = idx / (N - 1)`、`idx = round(norm * (N - 1))`
- `Bool`：`false = 0.0`、`true = 1.0`

### 2.3 ドメイン検証規則（`riffra-core`）

Score YAML だけでなく GUI・CLI・MCP すべてで一貫した制約を強制するため、以下を `riffra-core` のドメイン検証に置く：

- `InternalEffect::validate_and_normalize`：未定義のパラメータ ID、型不一致、非有限値（NaN / Inf）、範囲外の数値、未登録の `Choice` ラベルを拒否する。
- `Arrangement::has_automation_target` / レーン検証：内蔵エフェクトの `DeviceParameter` について、① カタログに `parameter_id` が存在すること、② `automatable == true` であること、③ `Discrete` / `Bool` パラメータの補間が `Step` であることを検証する。
- `Mixer` の `SidechainSend` 検証：宛先が内蔵エフェクトの場合、`InternalEffectCatalog::supports_sidechain(effect_type)` が `true`（`compressor`）であることを検証し、非対応（`eq` / `utility`）を拒否する。

---

## 3. Score YAML 仕様（`riffra-runtime/src/score*`）

### 3.1 `effects[]` の記法

`effects[]` の各要素は `id` と、排他的な `vst3` または `native`、任意の `bypassed`（既定 `false`）を持つ。

```yaml
effects:
  - id: vocal-eq
    native:
      type: eq
      params:
        hpf_enabled: true
        hpf_hz: 90
        hpf_slope: 24
        band2_hz: 320
        band2_gain_db: -2.5
        band2_q: 1.8
        band5_type: high_shelf
        band5_hz: 10000
        band5_gain_db: 1.5
  - id: vocal-comp
    native:
      type: compressor
      mode: clean
      params:
        detector: rms
        threshold_db: -18
        ratio: 3.5
        attack_ms: 12
        release_ms: 120
        knee_db: 6
        sc_hpf_hz: 100
        makeup_db: 2.0
        mix: 85
  - id: bass-util
    native:
      type: utility
      params:
        mono_bass_enabled: true
        mono_below_hz: 120
        width: 100
```

- `vst3` と `native` の同時指定・両方省略は検証エラー。
- `mode` はモードを持つエフェクトで指定（省略時は既定モード）。モードを持たないエフェクトへの `mode` 指定はエラー。
- `params` の離散値で YAML 数値が書かれた場合（例：`hpf_slope: 24`）は、配列インデックスではなく **ラベル文字列（`"24"`）として `choices` と照合**する。

### 3.2 `mix.automation`・`mix.sidechain`・Score Export

- **`mix.automation` の解析分離**：`score/production/mix.rs` の構文解析段階ではエフェクト対象（VST3 か内蔵か）が未確定のため、点データの値型検証（0..1 正規化制限等）を解決・検証段階へ移す。内蔵エフェクト対象では物理値（数値・真偽値・離散ラベル）を受理し、`InternalEffectCatalog::to_normalized` で `0.0..=1.0` へ変換する。`linear` 補間は正規化（カーブ）空間で行うため、`Hz` や `Q` は幾何的（オクターブ等間隔）に変化する。
- **`score_yaml/export`**：`EffectDeviceSource::Internal` を `native: { type, mode?, params }` として出力する（既定値と一致する項目は省略）。`mix.automation` の点も `from_normalized` で物理値へ戻して出力する。

---

## 4. ランタイム・命令・投影・版試聴（`riffra-runtime`）

### 4.1 境界原則と命令（GUI / CLI / MCP 共通）

`AGENTS.md` の境界規則（Rust が正準状態と意味を所有し、C++ が実行を所有する）に従い、**内蔵エフェクトのパラメータ照会・設定・フォーマットはすべて Rust 側（`InternalEffectCatalog` ＋ 正準状態）で完結させ、C++ サイドカーへ問い合わせない**。これにより Safe Mode や音声エンジン停止中でも内蔵エフェクトの追加・編集・照会が動作する。

- **追加**：`effect.add`（`EffectAddParams`）および `rig.effect.add` に `native: Option<NativeEffectAddSpec>`（`{ effect_type, name?, params? }`、VST3 指定と排他）を追加する。`name` 省略時はカタログの既定表示名（`"EQ"` / `"Compressor"` / `"Utility"`）を使う。
- **一括編集（AI / CLI / 確定コミット用）**：`effect.native.set`（`{ owner, device_id, effect_type?, params }`）を新設し、複数パラメータ変更を 1 コミット・1 リビジョンで適用する。`effect_type` の変更は同一 `kind` 内のモード切替のみ許可し、別 `kind` への変更は検証エラーとする。
- **GUI ドラッグ用ライブプレビュー**：スライダー操作中は正準コミットを走らせず、サイドカー命令 `SetInternalEffectPreviewParams`（`{ owner, deviceId, parameterValues }`）で C++ 実行インスタンスへ直接送り、ポインタ解放時に `effect.native.set` で 1 回コミットする。
- **観測性（AI・GUI 向け出力拡張）**：
  - `TrackEffectSummary`（`api/output/session.rs`）を拡張し、内蔵エフェクトでは `effect_type` と物理値の `params` を返す（VST3 の `path` は `Option` または判別型へ）。
  - `DeviceParameterInfo`（`api/output/device.rs`）に正規化値 `value`（`0..1`）に加えて `native_value: Option<InternalParamValue>`・`unit`・`min`・`max` を持たせ、AI は物理単位で読み書きでき、Desktop（`model/automation.ts` 等）は Rust が返す正規化値をそのまま参照して TS 側でのカーブ再実装を避ける。
  - `compressor` のゲインリダクション量（ブロック内ピーク／平均 `gr_db`）をサイドカーのステータス応答（`internalEffectMeters: [{ deviceId, grDbPeak, grDbAvg }]`）経由で読み出せるようにする。
- **既存命令の扱い**：
  - `device.parameters` / `device.parameter.get` / `device.parameter.set` / `device.parameter.format` は内蔵エフェクトに対して Rust カタログで応答する。
  - VST3 専用命令（`plugin.editor.open` / `plugin.state.*` / `plugin.preset.set` / `replace_track_plugin` / `relink_missing` / `replace_missing_plugin` / `import_plugin_state`）が内蔵エフェクトを対象とした場合は明確なエラーを返す。
  - Rig 複製（`RigPatch`）・履歴ラベル（`change-label.ts`）・Safe Mode（内蔵エフェクト操作を許可）をすべて `EffectDeviceSource` へ追随させる。

### 4.2 実行グラフ投影（`execution/contract.rs`, `execution/project.rs`, `execution/rig.rs`）

`GraphPluginDevice` を `GraphEffectDevice` へ置き換える。

```rust
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum GraphEffectDevice {
    Vst3 {
        id: String,
        path: String,
        state: GraphPluginState, // bypass は既存の state.bypassed をそのまま使用
    },
    Internal {
        id: String,
        effect_type: riffra_core::InternalEffectType,
        bypassed: bool,
        /// 生成カタログの index 順に展開済みの物理値配列
        parameter_values: Vec<f64>,
    },
}
```

- **バイパス時の投影規則**：
  - `Vst3`：従来通り Track / Bus / Master では `bypassed == true` を投影から除外する（Rig のみ含む）。
  - `Internal`：**常に投影へ含める**（インスタンス保持コストが極めて小さく、A/B バイパス切替のたびに隣接 VST3 を含むチェーン再ロードを起こさないため）。バイパスは C++ 側で 15 ms クロスフェードにより無音切替する。
- `LoadProgress` の `path` 相当とクラッシュブレッドクラムには `"internal:<kind>"` を記録し、診断・障害箇所の特定に使う（常時投影規則と矛盾する自動検疫除外は行わない）。
- `contracts/execution-graph/` のフィクスチャを `GraphEffectDevice` へ更新し、Rust 生成 → C++ デコードの一致を固定する。

### 4.3 版試聴（`host/audition.rs`）

`plays_live` の一致判定は **VST3 デバイス（音源・エフェクト）の集合と状態のみ** を対象とする。内蔵エフェクトの追加・削除・順序変更・パラメータ変更・バイパス変更だけの差分はオフライン書き出しを行わず、**Live 試聴**で即時切り替えする。

---

## 5. C++ 音声エンジン基盤（`native/audio-engine`）

### 5.1 `EffectRuntime` 抽象化と `PluginChain`

`PluginChain` が VST3 と内蔵エフェクトを混在実行できるよう、実行専用の薄い抽象 `EffectRuntime`（`src/plugins/EffectRuntime.h`）を導入する（パラメータ表示文字列やフォーマット責務は持たせない）。

- **`Vst3EffectRuntime`**：既存の `PluginRack` をラップ（メッセージスレッド委譲・エディタホスト・クラッシュブレッドクラム・状態保存を維持）。
- **`InternalEffectRuntime`**（`src/effects/InternalEffectRuntime.h`）：`InternalEffectProcessor` 派生クラスを所有。
  - **メッセージスレッド不要**：生成・パラメータ更新・破棄はワーカースレッド上で完結し、`PluginStepDispatch` へ委譲しない。
  - **リアルタイム安全**：`prepare(sampleRate, maxBlockSize)` で全バッファ・フィルター状態を事前確保し、`process()` 中はメモリ確保・ロック・I/O を行わない。
  - **バイパス切替**：15 ms 線形クロスフェードで Dry と Wet を切り替える。
  - **デノーマルと NaN 復旧**：`process()` 先頭で `juce::ScopedNoDenormals` を適用。非有限値を検出した場合は出力ブロックをゼロクリアしたうえで **`processor->reset()` を呼び出し**、フィルター状態への NaN 残留を防ぐ。
  - **`IdleSuspension` との決定論一致**：リアルタイム休止からの再開時に経過サンプル数を渡す `advanceSilence(int numSamples)` を備え、`compressor` のエンベロープだけでなくパラメータスムーザーと 15 ms クロスフェードも解析的に進めることでオフライン書き出しと一致させる。
  - **Sidechain**：`PluginSidechainCapability` を申告し、有効時は `PluginChain` の `sidechainBuffer` を `process()` で受け取る。
  - **GR メータリング**：ブロック処理後に `grDbPeak` / `grDbAvg` を原子変数へ記録し、診断・ステータスから読み出せるようにする。

### 5.2 チェーン使い回し・差分適用・オートメーション

既存の `TimelineSnapshotBuilder.cpp`（Track / Bus / Master）および `RigEngine.cpp` の使い回し判定を以下へ統一する：

1. **トポロジ判定（`sameEffectTopology`）**：`Vst3` は `(id, path)`、`Internal` は `(id, effect_type)` の順序一致で判定する。
2. **デバイス単位の再利用**：
   - トポロジが一致し、かつチェーン内の全 `Vst3` デバイスの永続状態が一致する場合（Rig では VST3 状態はエディタ所有のためトポロジ一致のみで可）、**既存 `PluginChain` を再利用**し、全 `Internal` デバイスに対して新しい `parameter_values` と `bypassed` だけをロックフリーに差分適用する。
   - デバイス ID 列および全 `Vst3` が一致し、特定の `Internal` デバイスの `effect_type`（モード）だけが変更された場合は、チェーン全体ではなく **該当 `Internal` デバイスのみを差し替える**（隣接 VST3 を再ロードしない）。
   - これにより、内蔵エフェクトのパラメータ変更・モード切替・バイパス A/B・Live 試聴切替で、同じチェーン内の VST3（SampleTank 等）が再ロードされることを完全に防ぐ。
3. **オートメーション評価（ブロックサイズ非依存）**：
   - `PluginParameterAutomation` の対象を `EffectRuntime*` へ一般化する。
   - 内蔵エフェクトのオートメーションは **タイムラインの絶対サンプル位置に揃えた 32 サンプルの固定制御グリッド** で評価し、フィルター係数更新も同じグリッドで行う（`blockSize = 64` と `512` で一致する）。
   - `linear` 補間レーンは評価値を直接適用し、15 ms スムージングは手動編集・ライブプレビュー・`step` 補間の段差にのみ適用する。
   - 既存の `inputLatency`（PDC 補正）・停止時の `staticValue` 復帰・`automationPreview`・再生中の編集禁止（`isAutomationActive`）をすべて引き継ぐ。
4. **リセット**：`reset()` は全フィルター状態・エンベロープを初期化し、全スムーザーを現在目標値へ即時スナップさせる。

---

## 6. 基礎 DSP 3 機能の詳細仕様（音質設計）

すべての内蔵エフェクトはステレオ（2 ch）処理とし、**44.1 kHz〜192 kHz** の任意サンプルレートに対応する。連続パラメータの手動変更スムージングは時定数 $\tau = 5\text{ ms}$（15 ms で 95% 到達）とし、`Hz`・`Q` は log 領域、`dB` は dB 領域で平滑化する。離散切替（`enabled` / `type` / `slope` / `invert`）は 15 ms クロスフェードでクリックを防ぐ。

### 6.1 `eq`（Parametric EQ + HPF/LPF — `#1`）

#### 信号経路

```text
Input → HPF (12/24 dB/oct) → Band 1..5 (SVF) → LPF (12/24 dB/oct) → Output Trim → Output
```

#### DSP 設計

- **トポロジーと演算精度**：Andrew Simper 方式の **Linear Trapezoidal ZDF-SVF（`double` / `f64`）** を採用し、Bell / Low Shelf / High Shelf / HPF / LPF を単一トポロジーの出力混合で実装する。Direct Form Biquad に比べて高速変調・オートメーション時の過渡安定性が高い。
- **HPF / LPF**：`12 dB/oct` は 2 次 Butterworth（$Q = 1/\sqrt{2}$）、`24 dB/oct` は 4 次 Butterworth 2 段縦続（$Q_1 = 0.54119610$, $Q_2 = 1.30656296$）。
- **ナイキスト近傍と精度**：実効周波数は `min(hz, sampleRate * 0.48)` で tan プリワーピングの特異点を避ける。48 kHz 環境で 10 kHz 以下の中心周波数ゲイン精度は ±0.2 dB 以内、16 kHz でも ±0.5 dB 以内を基準とする。
- **クリック防止とスキップ**：`bandN_enabled` はゲインを 0 dB へ滑らかに戻す形で実装し、スムーザーが 0 dB 近傍（`< 1e-6 dB`）へスナップしたときのみバンド処理をスキップする。`hpf_enabled` / `lpf_enabled` / `hpf_slope` / `lpf_slope` / `bandN_type` の切替は 15 ms クロスフェードとする。
- **Shelf の Q 保護**：`bandN_type` が `low_shelf` / `high_shelf` の場合、実効 Q を `0.3..=2.0` へ制限し、Bell（高 Q）から Shelf へ切り替えた際の意図しない共振ピークを防ぐ。
- **レイテンシ / テール**：レイテンシ `0` samples。テールは全フラット時は `0` samples、アクティブ時は低域高 Q ベルの減衰が切れないよう保守的に `ceil(0.5 * sampleRate)`（500 ms）を返す。

#### パラメータ一覧（初期状態は完全フラット）

|  index | id                                  | 単位     | 範囲          | 既定値                                   | カーブ   | automatable | 備考                 |
| -----: | ----------------------------------- | -------- | ------------- | ---------------------------------------- | -------- | ----------- | -------------------- |
|      0 | `hpf_enabled`                       | Bool     | `false/true`  | `false`                                  | Discrete | `false`     | 15 ms クロスフェード |
|      1 | `hpf_hz`                            | Hz       | `20..1000`    | `80.0`                                   | Log2     | `true`      |                      |
|      2 | `hpf_slope`                         | Discrete | `["12","24"]` | `"24"`                                   | Discrete | `false`     | dB/oct               |
|      3 | `lpf_enabled`                       | Bool     | `false/true`  | `false`                                  | Discrete | `false`     | 15 ms クロスフェード |
|      4 | `lpf_hz`                            | Hz       | `1000..20000` | `18000.0`                                | Log2     | `true`      |                      |
|      5 | `lpf_slope`                         | Discrete | `["12","24"]` | `"24"`                                   | Discrete | `false`     | dB/oct               |
|  6〜10 | `band1_{enabled,type,hz,gain_db,q}` | 下記     | 下記          | `true, "low_shelf", 100.0, 0.0, 0.71`    | 下記     | 下記        | Band 1               |
| 11〜15 | `band2_{enabled,type,hz,gain_db,q}` | 下記     | 下記          | `true, "bell", 300.0, 0.0, 1.0`          | 下記     | 下記        | Band 2               |
| 16〜20 | `band3_{enabled,type,hz,gain_db,q}` | 下記     | 下記          | `true, "bell", 1000.0, 0.0, 1.0`         | 下記     | 下記        | Band 3               |
| 21〜25 | `band4_{enabled,type,hz,gain_db,q}` | 下記     | 下記          | `true, "bell", 3500.0, 0.0, 1.0`         | 下記     | 下記        | Band 4               |
| 26〜30 | `band5_{enabled,type,hz,gain_db,q}` | 下記     | 下記          | `true, "high_shelf", 10000.0, 0.0, 0.71` | 下記     | 下記        | Band 5               |
|     31 | `output_db`                         | dB       | `-24..24`     | `0.0`                                    | Linear   | `true`      | 出力トリム           |

各バンド共通の 5 パラメータ（バンド内順序：`enabled` → `type` → `hz` → `gain_db` → `q`）：

- `bandN_enabled`（Bool、`automatable: true`、`step` のみ、内部は 0 dB ランプ）
- `bandN_type`（Discrete、`["bell", "low_shelf", "high_shelf"]`、`automatable: false`）
- `bandN_hz`（Hz、`20..20000`、Log2、`automatable: true`）
- `bandN_gain_db`（dB、`-24..24`、Linear、`automatable: true`）
- `bandN_q`（Q、`0.2..16.0`、Log2、`automatable: true`、Shelf 時は実効 `0.3..=2.0`）

---

### 6.2 `compressor`（`mode: clean` — `#3`）

#### 信号経路

```text
Detector Source (Self or External Sidechain)
   ↓ 内蔵 Sidechain HPF (12 dB/oct SVF, f64, 常時有効)
   ↓ Stereo Link 検出（Peak または 5 ms RMS）→ dB 変換（下限 -200 dBFS）
   ↓ Soft / Hard Knee 静的ゲイン計算 → 指数 Attack / Release 平滑化
   ↓
Main Input (L, R) ──┬── × Gain Reduction × Makeup Gain ── Wet ──┐
                    └──────────────────────────────────── Dry ──┴── Blend (mix) → Output Trim → Output
```

#### DSP 設計

- **検出方式（`detector`）**：`peak`（`max(|detL|, |detR|)`）と `rms`（5 ms 指数移動二乗平均の平方根、L/R リンク）を選択可能にする。低域ベースやボーカルで短いリリース時の波形追従歪みを避けたい場面では `rms` を選べる。
- **内蔵サイドチェイン HPF**：`20..500 Hz` の `f64` 12 dB/oct SVF を **常時有効** とし、20 Hz 付近でのオン／オフ不連続をなくす。
- **外部サイドチェイン**：`PluginSidechainCapability { available: true, mono: true, stereo: true }` を申告。接続時は自動的に補助入力を検出ソースへ切り替える。
- **dB 変換下限と Knee 分岐**（入力 $x = \max(20\log_{10}(\text{level}), -200.0)$、閾値 $T$、レシオ $R$、ニー幅 $W$、傾き $s = 1 - 1/R$）：
  - $W \le 10^{-6}$（Hard Knee）：$GR = -s \cdot \max(x - T, 0)$（$0/0$ 回避）
  - $W > 10^{-6}$（Soft Knee）：
    - $2(x - T) < -W$：$GR = 0$
    - $2|x - T| \le W$：$GR = -s \cdot \dfrac{(x - T + W/2)^2}{2W}$
    - $2(x - T) > W$：$GR = -s \cdot (x - T)$
- **Attack / Release 時定数**：dB ドメインでの 1 次指数フィルタ。$\tau$ は **63.2%（$1 - 1/e$）到達時間** として $\alpha = \exp(-1 / (\tau \cdot f_s))$ で計算する。
- **ゲイン構成**：`makeup_db` は Wet 経路のみ、`output_db` は Dry/Wet 合成後の最終出力へ掛ける。
- **GR メータリング**：ブロックごとの最大・平均ゲインリダクション量（負の dB 値）をランタイムステータスへ公開する。
- **レイテンシ / テール**：`0` samples / `0` samples。

#### パラメータ一覧（`InternalEffectType::Compressor(CompressorMode::Clean)`）

| index | id             | 単位     | 範囲             | 既定値   | カーブ   | automatable | 備考                     |
| ----: | -------------- | -------- | ---------------- | -------- | -------- | ----------- | ------------------------ |
|     0 | `detector`     | Discrete | `["peak","rms"]` | `"peak"` | Discrete | `false`     | `rms` は 5 ms 窓         |
|     1 | `threshold_db` | dB       | `-60..0`         | `-18.0`  | Linear   | `true`      |                          |
|     2 | `ratio`        | Ratio    | `1.0..20.0`      | `2.0`    | Log2     | `true`      |                          |
|     3 | `attack_ms`    | ms       | `0.1..200.0`     | `10.0`   | Log2     | `true`      | 63.2% 到達時間           |
|     4 | `release_ms`   | ms       | `5.0..2000.0`    | `100.0`  | Log2     | `true`      | 63.2% 到達時間           |
|     5 | `knee_db`      | dB       | `0.0..24.0`      | `6.0`    | Linear   | `true`      | `0` = Hard Knee          |
|     6 | `sc_hpf_hz`    | Hz       | `20.0..500.0`    | `20.0`   | Log2     | `true`      | 常時有効（20 Hz = 透過） |
|     7 | `makeup_db`    | dB       | `-12.0..24.0`    | `0.0`    | Linear   | `true`      | Wet 側メイクアップ       |
|     8 | `mix`          | Percent  | `0.0..100.0`     | `100.0`  | Linear   | `true`      | パラレル圧縮 Dry/Wet     |
|     9 | `output_db`    | dB       | `-24.0..24.0`    | `0.0`    | Linear   | `true`      | 最終出力トリム           |

---

### 6.3 `utility`（`#5`）

#### 信号経路

```text
Input → Input Trim (input_db) → Phase Invert (L / R) → M/S 分解 → Side HPF (mono_below_hz) & Stereo Width → L/R 再合成 → Output Trim (output_db) → Output
```

#### DSP 設計

- **低域モノ化（`mono_bass_enabled` / `mono_below_hz`）**：
  - M/S 分解（$M = 0.5(L + R)$, $S = 0.5(L - R)$）のあと、**$M$ は一切加工せず通過させ、$S$ にのみ `f64` 4 次 Butterworth HPF（24 dB/oct）を掛ける**。
  - **設計根拠とトレードオフ**：LR4 で L/R 双方を分割すると Mid（モノラルキックやベース本体）にも 360° の位相回転が入ってしまう。Side 専用 HPF にすることで、**すでにモノラルの低音はビット単位で無劣化**となる。クロスオーバー付近のステレオ成分では M と S の間にわずかな位相差が生じるが、低域モノ化の主目的（低域の芯の保持と不要な Side 除去）において最も実害が少ない。
  - `mono_bass_enabled` と `mono_below_hz`（`20..500 Hz`, `Log2`）を分離し、`mono_bass_enabled` の切替は 15 ms クロスフェードで行う。
- **ステレオ幅（`width`）**：$S' = S_{\text{filtered}} \cdot (\text{width} / 100.0)$、`L' = M + S'`、`R' = M - S'`。Side HPF の後に適用することで、低域モノ化の後に幅を広げても低域の Side が復活しない。
- **極性反転（`invert_left` / `invert_right`）**：GUI での切替時にクリックが出ないよう、乗数 `+1.0 ↔ -1.0` を 15 ms でクロスフェードする。
- **レイテンシ / テール**：`0` samples / `0` samples。

#### パラメータ一覧

| index | id                  | 単位    | 範囲          | 既定値  | カーブ   | automatable | 備考                               |
| ----: | ------------------- | ------- | ------------- | ------- | -------- | ----------- | ---------------------------------- |
|     0 | `input_db`          | dB      | `-24.0..24.0` | `0.0`   | Linear   | `true`      | 入力トリム                         |
|     1 | `width`             | Percent | `0.0..200.0`  | `100.0` | Linear   | `true`      | `0`=Mono, `100`=原音, `200`=Wide   |
|     2 | `mono_bass_enabled` | Bool    | `false/true`  | `false` | Discrete | `false`     | 15 ms クロスフェード               |
|     3 | `mono_below_hz`     | Hz      | `20.0..500.0` | `120.0` | Log2     | `true`      | Side 専用 24 dB/oct HPF            |
|     4 | `invert_left`       | Bool    | `false/true`  | `false` | Discrete | `false`     | L 極性反転（15 ms クロスフェード） |
|     5 | `invert_right`      | Bool    | `false/true`  | `false` | Discrete | `false`     | R 極性反転（15 ms クロスフェード） |
|     6 | `output_db`         | dB      | `-24.0..24.0` | `0.0`   | Linear   | `true`      | 出力トリム                         |

---

## 7. 画面（`apps/desktop`）

- `apps/desktop/src-tauri/src/types.rs` へ新規型（`EffectDeviceSource`, `InternalEffect`, `InternalEffectType`, `InternalParamValue`, `NativeEffectAddSpec` 等）を登録し、`npm run gen:types` で TypeScript 型を生成する。
- `session-read-model.ts`、`model/automation.ts`、`change-label.ts` およびデバイス行コンポーネントを `EffectDeviceSource` へ追随させる。
- Track / Bus / Master / Rig のエフェクト追加メニューから内蔵エフェクト（EQ / Compressor / Utility）を追加可能にする。
- 内蔵エフェクト行では VST3 専用操作を非表示にし、`DeviceParameterInfo` から生成する汎用パラメータ UI（ドラッグ中はライブプレビュー、解放時に `effect.native.set` で 1 コミット）を提供する。TS 側にはパラメータの範囲・単位・カーブをハードコードしない。

---

## 8. テスト

### 8.1 C++ 共通 DSP スモークテスト（全内蔵エフェクト自動適用）

`native/audio-engine/tests/effects/InternalEffectSmokeTest.cpp` で全 `InternalEffectType` に以下を自動検証する：

1. **数値安全**：無音・単位インパルス・サイン波（100 Hz / 1 kHz / 10 kHz）・0 dBFS ノイズで NaN / Inf / 異常発散（`> +60 dBFS`）が出ないこと。NaN 注入後に内部状態が自動リセットされ、後続の正常信号が復旧すること。
2. **DC オフセット**：無音および対称サイン波入力で DC 成分が蓄積しないこと。
3. **リセット決定論**：処理後に `reset()` を呼び、同一入力を再処理した出力が一致すること。
4. **ブロックサイズ非依存**：`blockSize = 64` と `blockSize = 512`（オートメーション付き含む）の出力差が `< 1e-5` であること。
5. **スムージング**：1 kHz・`-6 dBFS` サイン波入力中に連続パラメータを急変させ、出力を 4 kHz 高域通過フィルタ（4 次 Butterworth）に通した残差ピーク（クリック成分）が `-40 dBFS` 未満に収まること。
6. **サンプルレート耐性**：`44100 / 48000 / 88200 / 96000 / 192000 Hz` すべてで通過すること。

### 8.2 C++ 個別 DSP 音響特性・統合テスト

- **`eq`**：全フラット時のパススルー一致（`< 1e-6`）、10 kHz 以下の各バンド中心ゲイン精度（±0.2 dB）、HPF/LPF の 12 / 24 dB/oct 減衰スロープ、Bell 高 Q → Shelf 切替時の Q クランプ、離散切替時のクリック不在。
- **`compressor(clean)`**：ステレオリンク一致、Hard/Soft Knee（`knee_db = 0` の $x = T$ 含む）の静特性精度、`peak` / `rms` 検出差、Attack / Release の 63.2% 到達時間、内蔵 SC HPF による 50 Hz 信号の無視、外部 Sidechain 入力による GR、`mix = 0%` パススルー、GR メーター値の一致、`advanceSilence` 後のオフライン一致。
- **`utility`**：モノラル入力＋`mono_bass_enabled = true` でビット一致（Mid 無劣化）、`mono_below_hz = 150` で 60 Hz 逆相 Side 信号が 30 dB 以上減衰すること、`width = 0%` 完全モノ、`width = 100%` パススルー、`invert_*` 切替時のクリック不在。
- **統合**：`PluginChain` の VST3 ＋ 内蔵混在実行、内蔵パラメータ変更・バイパス切替時に同チェーンの VST3 が再ロードされないこと（`loadCount` 不変）、`TimelineEngine` 可変ブロック長（64/128/256/512）と `OfflineRenderer` の出力一致、Rig・録音 Processed 生成・Automation の動作確認。

### 8.3 Rust / 契約 / Desktop テスト

- `riffra-core`：カタログ定義の一意性、正規化往復精度、C++ 生成ヘッダ鮮度検証、スキーマ v5 検証、`Arrangement` オートメーション／サイドチェインのドメイン検証。
- `riffra-runtime`：Score YAML import/export 往復（離散ラベル照合含む）、`mix.automation` 物理値⇔正規化変換、`effect.native.set` の 1 コミット更新、`plays_live` Live 判定、Safe Mode 動作、実行グラフ契約フィクスチャ検証。
- `apps/desktop`：`npm run typecheck`・`npm run build`・`npm run test`。

---

## 9. 実装順序と作業分割（マルチエージェント前提）

並列実装時のビルド破綻と重複実装を防ぐため、**契約・コンパイル基盤の確定 → 言語・層別の 3 並列実装 → 統合・検証** の 3 段階で進める。

### 重複実装を防ぐルール

- **カタログの単一正本化**：Rust `InternalEffectCatalog` を唯一の正本とし、C++ `InternalEffectCatalog.h` は Rust から生成・鮮度テストで一致を強制する。他レーンでのハードコードを禁止する。
- **C++ 共通 DSP 部品の集約**：スムーザー・`f64` ZDF-SVF・dB⇔linear 変換・デノーマル保護・クロスフェーダーは `native/audio-engine/src/effects/InternalDspPrimitives.h` 1 箇所に集約する。
- **Desktop 側での再定義禁止**：`apps/desktop` は `npm run gen:types` の生成型と Rust が返す `DeviceParameterInfo` のみを使い、パラメータ範囲・単位・カーブを TS 側へ書かない。

### 第 1 段階：契約・型・コンパイル基盤の確定（直列・1 エージェント）

ワークスペース全体が新スキーマ・新契約でコンパイルできる土台を最初に完成させる。

- **所有範囲**：
  - `crates/riffra-core/`（`EffectDeviceSource`, `InternalEffect`, `InternalEffectType`, `InternalParamValue`, `InternalEffectCatalog`, `DOCUMENT_SCHEMA_VERSION = 5`, `DeviceRef` 整理、ドメイン検証）
  - `crates/riffra-runtime/src/api/{params,output,table.rs}`（`effect.native.set` 等コマンド登録・出力型）、`src/audio/{wire/,commands.rs}`（`SetInternalEffectPreviewParams`・`internalEffectMeters` の wire 契約）、`src/execution/contract.rs`（`GraphEffectDevice`）、既存 `EffectDevice.plugin` 参照箇所のコンパイル追随
  - `crates/riffra-host/`（RigStore 等、新スキーマ追随）
  - `apps/desktop/src-tauri/src/types.rs` ＋ `npm run gen:types` の実行
  - `native/audio-engine/src/contract/{ExecutionGraph.h,ExecutionGraphDecoder.cpp,SidecarCommands.*,SidecarMessages.*}`
  - `native/audio-engine/src/effects/InternalEffectCatalog.h`（Rust カタログからの生成出力）
  - `contracts/execution-graph/`（新契約フィクスチャ）
- **完了条件**：`cargo test --workspace` と `npm run gen:types` が通り、Rust 側の全契約・wire 型・生成 C++ カタログが確定していること。

### 第 2 段階：言語・層別の並列実装（3 エージェント並列・ファイル所有分離）

| レーン           | 担当領域                            | 所有ファイル                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 | 完了条件                                                                                                                                                                                                                                                        |
| ---------------- | ----------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **A（C++）**     | 音声エンジン基盤 ＋ 基礎 DSP 3 機能 | `native/audio-engine/src/plugins/`（`EffectRuntime.h`, `PluginChain.*`, `PluginRack.*`）、`src/effects/`（`InternalDspPrimitives.h`, `InternalEffectRuntime.*`, `InternalEffectProcessor.h`, `InternalEffectRegistry.*`, `EqProcessor.*`, `CompressorProcessor.*`, `UtilityProcessor.*`）、`src/app/commands/`、`src/timeline/{TimelineSnapshotBuilder.cpp,TimelineEngineDevices.cpp}`、`src/rig/RigEngine.cpp`、`src/{timeline,recording,render}/` 追随、`tests/effects/`、`CMakeLists.txt` | **最初の作業として契約デコードテストを通したうえで**、使い回し・モード単体差替・バイパス 15 ms クロスフェード・32 サンプル制御グリッド・`advanceSilence`・`SetInternalEffectPreviewParams`・GR メータリング・共通スモークテスト・個別音響テスト・`ctest` 全通過 |
| **B（Rust）**    | Score YAML・命令・投影・版試聴      | `crates/riffra-runtime/src/{score,score_yaml,execution/project.rs,execution/rig.rs,host/audition.rs,dispatcher/device.rs,session/adapter/devices.rs}`                                                                                                                                                                                                                                                                                                                                        | Score import/export、`mix.automation` 解決段階検証、`effect.native.set`・ライブプレビュー wire 接続・GR メーター読み出し・Safe Mode・`plays_live` Live 判定、`cargo test -p riffra-runtime` 全通過                                                              |
| **C（Desktop）** | React UI・状態モデル                | `apps/desktop/src/`（`session-read-model.ts`, `model/automation.ts`, `change-label.ts`, デバイス追加メニュー・汎用パラメータ UI）                                                                                                                                                                                                                                                                                                                                                            | `EffectDeviceSource` 追随、内蔵エフェクト追加・ライブプレビュー付きパラメータ操作、`npm run typecheck` / `build` / `test` 通過                                                                                                                                  |

### 第 3 段階：統合・全体検証・文書反映（直列・1 エージェント）

1. 全レイヤーの検証を通す：
   - Rust：`cargo fmt --all --check` / `cargo clippy --workspace --all-targets -- -D warnings` / `cargo test --workspace`
   - C++：`.\native\audio-engine\build.ps1 -Configuration Debug`
   - Desktop：`npm run gen:types` / `npm run typecheck --workspace @riffra/desktop` / `npm run build --workspace @riffra/desktop` / `npm run test`
2. 統合検証：`score.yaml`（内蔵 `eq` / `compressor` / `utility` ＋ 外部 VST3 混在）の `score validate` → `import-score` → `render start --wait`、および C++ の `TimelineEngine`（可変ブロック長）vs `OfflineRenderer` 一致テストを確認する。
3. 正本ドキュメントへ確定仕様を反映する：`docs/data-model.md`・`docs/score-yaml.md`・`docs/audio-engine.md`・`docs/ipc.md`・`docs/mcp.md`・`docs/test-strategy.md`。
