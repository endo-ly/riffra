# エフェクト構成方針（Riffra ネイティブ組み込み正本）

AI と人間が `score.yaml` および GUI から高精度に音作り・ミックスを行うための、エフェクト構成・責務分離・実装計画の正本。各 PR の詳細設計は本書を起点に起こす。

---

## 1. 設計の結論

**Riffra の C++ 音声エンジン（C++20 / JUCE 9）へのネイティブ組み込みを本命とし、外部 VST3 エフェクトは代替困難な 2 種（ZL Equalizer / Xfer OTT）に限定する。Surge XT Effects は標準構成から外す。**

- **AI 制御精度の最大化**：外部 VST3 の state ハックや `0.0〜1.0` 非線形パラメータを排し、`score.yaml` から物理単位（Hz / dB / ms / 音価 / %）で直書きでき、検証・書き出し・版試聴を高速化する。
- **アルゴリズム品質の担保**：数学的に答えが決まる基礎処理は `juce::juce_dsp` を活かした標準 DSP で実装し、聴感チューニングが音質を左右する質感・空間系は **Airwindows（MIT・C++）** を FFI なしで直接取り込む。
- **命名体系の統一**：`score.yaml`・正準モデル・GUI には Airwindows の作者固有・バージョン付き名称を露出させず、Sonalloy と一貫した **13 の機能名（＋必要なものだけ `mode`）** に統一する。Airwindows は内部アルゴリズムとして隠蔽する。

---

## 2. 責務の境界（Riffra / Sonalloy / 外部 VST3）

| 担当                         | 責務                                                                                                                                                                     | 技術スタック・実装位置                                                                 |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------- |
| **Riffra（DAW・ミキサー）**  | 音源の種類を問わず複数トラックを混ぜ、空間に配置し、1 曲として仕上げる。Track / Group / Return / Master / Rig 共通のエフェクトを提供する                                 | 正準モデル：Rust（`riffra-core`）<br>音声実行：C++20 / JUCE 9（`native/audio-engine`） |
| **Sonalloy（シンセ・音源）** | 単体の楽器・音色として発音し成立させる。既存の 20 Processor は音色と一体の処理（発音・エンベロープ・ベロシティ連動）として現状維持し、DAW ミキシング向けの拡張は行わない | 本体・Processor：Rust（`sonalloy-core`）<br>外部公開：C ABI（`sonalloy-capi`）         |
| **外部 VST3**                | 生楽器音源（SampleTank 4 / MODO / Pianoverse 等）と、自作・移植コストが高い特化エフェクト 2 種（ZL Equalizer / Xfer OTT）に限定する                                      | VST3 プラグイン                                                                        |

### Riffra 独立実装とする設計根拠（共通ライブラリ化・Sonalloy 統合を採らない理由）

- **言語と FFI 境界**：Sonalloy の Processor は Rust、Riffra の音声エンジンと Airwindows は C++ である。共通化や Sonalloy 側への統合を行うと、新規 C ABI の維持や「C++（Airwindows）→ Rust（Sonalloy）→ C++（Riffra）」の無駄な言語往復が生じる。
- **リリース結合の回避**：Riffra は `FetchContent` の固定タグで Sonalloy を取得しているため、ミキシング用エフェクトを Sonalloy へ寄せると改修のたびに両リポジトリのリリース同期が必要になる。
- **既存モデルとの対称性**：Riffra の音源はすでに `TrackInstrumentSource = internal | vst3` で抽象化されている。エフェクトも対称に `EffectDeviceSource = internal | vst3` へ拡張することで、Track / Bus / Master / Rig / 録音 Processed 生成 / 版試聴 / Automation / Sidechain / GUI に一斉対応できる。
- **標準 DSP 重複の許容**：標準 DSP 6 機能（`eq` / `compressor(clean)` / `transient_shaper` / `filter` / `delay` / `phaser`・`flanger`）は機能カテゴリとして Sonalloy と重複するが、`juce::juce_dsp`（`IIR` / `StateVariableTPTFilter` / `Oversampling` / `DelayLine` / `LinkwitzRileyFilter` 等）がすでにリンク済みであり、責務分離のメリットが独立実装コストを上回る。

---

## 3. 確定構成一覧（14 役割 → Riffra 内蔵 13 機能名 ＋ 外部 VST3 2 種）

### 整理（土台・帯域・ダイナミクス）

|   # | 役割                           | 担当              | 機能名（`score.yaml`）                | 主な仕様・用途                                                                                       | 内部実装                                | Sonalloy との重複                          |
| --: | ------------------------------ | ----------------- | ------------------------------------- | ---------------------------------------------------------------------------------------------------- | --------------------------------------- | ------------------------------------------ |
|   1 | **Parametric EQ（+ HPF/LPF）** | Riffra 内蔵       | `eq`                                  | 5 Band + HPF/LPF（12/24 dB/oct）。不要な低域カット・共振除去・帯域分担                               | C++（`juce::dsp::IIR` `f64`）           | カテゴリ重複（Sonalloy は 3 Band）         |
|   2 | **Dynamic EQ**                 | 外部 VST3         | —（**ZL Equalizer**・OSS）            | 主役発音中だけ伴奏の競合帯域を動的減衰                                                               | 外部 VST3                               | なし                                       |
|   3 | **Clean Compressor**           | Riffra 内蔵       | `compressor`（`mode: clean`）         | 内蔵 SC HPF・外部 SC・ステレオリンク・Dry/Wet。音量安定化とピーク整理                                | C++ 自作                                | カテゴリ重複（内蔵 SC HPF は Riffra 固有） |
|   4 | **Limiter / Clipper**          | Riffra 標準＋内蔵 | `clipper`（最終保護は `meta.master`） | ドラムやバスのピーク成形と現代的な音圧・太さ                                                         | Airwindows `ADClip8`                    | なし                                       |
|   5 | **Utility**                    | Riffra 標準＋内蔵 | `utility`                             | `width` / `mono_below_hz`（位相保護クロスオーバー）＋ Gain / Phase（既存 Gain・Pan・Ducking を補完） | C++（`juce::dsp::LinkwitzRileyFilter`） | なし                                       |

### 質感・動き（倍音・輪郭・密度・変調）

|   # | 役割                                  | 担当                   | 機能名（`score.yaml`）                                   | 主な仕様・用途                                                                                | 内部実装                                                    | Sonalloy との重複                          |
| --: | ------------------------------------- | ---------------------- | -------------------------------------------------------- | --------------------------------------------------------------------------------------------- | ----------------------------------------------------------- | ------------------------------------------ |
|   6 | **Saturation / Tape**                 | Riffra 内蔵            | `saturator`（`mode: tape \| drive`）                     | `tape`（太さ・まとまり） / `drive`（上品な倍音）                                              | Airwindows `ToTape8` / `PurestDrive`                        | アルゴリズム別物（Sonalloy は単純 `tanh`） |
|   7 | **Character Comp / マルチバンド密度** | Riffra 内蔵＋外部 VST3 | `compressor`（`mode: character`）＋ **Xfer OTT**（無料） | `character` でドラム・バスの張り付き感、高密度な上下圧縮は `OTT`                              | Airwindows `Pressure5` ＋ 外部 VST3                         | なし                                       |
|   8 | **Transient Shaper**                  | Riffra 内蔵            | `transient_shaper`                                       | Attack / Sustain / Dry-Wet / ステレオリンク。輪郭強調や伴奏の後退                             | C++ 自作                                                    | カテゴリ重複                               |
|   9 | **Creative Filter**                   | Riffra 内蔵            | `filter`                                                 | LP/BP/HP + Resonance + 2x〜4x OS Drive。`mix.automation` でセクションやフレーズに動きを付ける | C++（`juce::dsp::StateVariableTPTFilter` + `Oversampling`） | カテゴリ重複                               |
|  10 | **Destructive / Lo-Fi**               | Riffra 内蔵            | `bitcrusher` ＋ `saturator`（`mode: wavefold`）          | `bitcrusher` でザラつき・ビット低減、`wavefold` で攻撃的な倍音変形                            | Airwindows `DeRez3` / `Fracture2`                           | アルゴリズム別物（`wavefold` はなし）      |

### 空間・時間（残響・反復・広がり）

|   # | 役割                | 担当        | 機能名（`score.yaml`）          | 主な仕様・用途                                                              | 内部実装                                                          | Sonalloy との重複                                    |
| --: | ------------------- | ----------- | ------------------------------- | --------------------------------------------------------------------------- | ----------------------------------------------------------------- | ---------------------------------------------------- |
|  11 | **Natural Reverb**  | Riffra 内蔵 | `reverb`（`mode: plate`）       | 生楽器・歌がチープにならないプレート残響。前段 Pre-Delay・後段 HPF/LPF 付き | Airwindows `kPlateA`                                              | アルゴリズム別物（Sonalloy は Dattorro）             |
|  12 | **Creative Reverb** | Riffra 内蔵 | `reverb`（`mode: ambient`）     | 現代的なアンビエント感・大きな広がり。前段 Pre-Delay・後段 HPF/LPF 付き     | Airwindows `Galactic3`                                            | アルゴリズム別物                                     |
|  13 | **Stereo Delay**    | Riffra 内蔵 | `delay`                         | 音価同期・ループ内 HPF/LPF・ピンポン・ドライ連動ダッキング                  | C++（`juce::dsp::DelayLine` + ループフィルタ + エンベロープ）     | カテゴリ重複（ループ EQ・ダッキングは Riffra 固有）  |
|  14 | **Modulation**      | Riffra 内蔵 | `chorus` / `phaser` / `flanger` | `chorus` で厚み・広がり、`phaser` / `flanger` で周期的うねり                | Airwindows `ChorusEnsemble` ＋ C++ 自作（or `juce::dsp::Phaser`） | `chorus` は別物、`phaser` / `flanger` はカテゴリ重複 |

---

## 4. リポジトリ別の実装・整備タスク

### `riffra`

- **内蔵エフェクト基盤**：`EffectDeviceSource = Internal | Vst3` の導入、物理単位パラメータ定義、`score.yaml`・`mix.automation`・`mix.sidechain`・`ExecutionGraph`・`PluginChain`・Rig・録音 Processed・版試聴・GUI 型生成（`npm run gen:types`）への一貫対応
- **標準 DSP / JUCE ベース実装（8 アルゴリズム）**：
  - `eq`（`#1`） / `compressor(clean)`（`#3`） / `utility`（`#5`） / `transient_shaper`（`#8`） / `filter`（`#9`） / `delay`（`#13`） / `phaser`・`flanger`（`#14`）
- **Airwindows MIT 統合（9 アルゴリズム → 6 機能名＋1 モード）**：
  - `clipper`（`#4`: `ADClip8`） / `saturator`（`#6`: `ToTape8`・`PurestDrive`、`#10`: `Fracture2`） / `compressor(character)`（`#7`: `Pressure5`） / `bitcrusher`（`#10`: `DeRez3`） / `reverb`（`#11`: `kPlateA`、`#12`: `Galactic3`） / `chorus`（`#14`: `ChorusEnsemble`）
  - `THIRD_PARTY_NOTICES.md` に Airwindows（MIT）を追記

### `sonalloy`

- **当面の機能追加なし**（DAW ミキシング向けのエフェクト拡張は行わない）。
- 既存プリセットの聴き比べでシンセ本体の出音にデジタル臭や硬さが出た場合のみ、シンセ品質改善として個別に修正する（実コード上の候補：`drive.rs` のオーバーサンプリング導入、`eq.rs` の `f64` 状態化など）。

### `creation`（環境・運用・スキル）

- **外部 VST3 の導入（最小 2 種）**：**ZL Equalizer**（`#2`）と **Xfer OTT**（`#7`）を導入し、`audio-plugins` スキルに使い方を反映する。
- **既存 Sonalloy プリセットの品質検証**：既存プリセット数種と SampleTank 4 の同カテゴリ音色を同フレーズで聴き比べ、素の実力とボトルネックを確認する（電子音の素の艶が不足する場合のみ **Vital** 導入を検討）。
- **スキル更新**：`riffra` の PR 完了後、`composition` / `audio-plugins` スキルを本構成へ切り替える。

---

## 5. 実装フェーズ（PR 分割方針）と必須品質要件

### `riffra`（3 PR 構成）

| PR       | 対象                                                                                                                                                                                              | 変更レイヤーと確定事項                                                                                                                                                                                                                                                                                                     |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **PR 1** | **内蔵エフェクト基盤** ＋ 基礎 3 機能（`eq` `#1` / `compressor(clean)` `#3` / `utility` `#5`）＋ **共通 DSP スモークテスト**                                                                      | `riffra-core`（`EffectDeviceSource::Internal`）・`riffra-host`/`riffra-runtime`（`score.yaml`・`ExecutionGraph`・Automation・Sidechain・版試聴再利用）・`native/audio-engine`（`EffectRuntime` 抽象化・`PluginChain` 混在実行・Rig/録音/PDC/IdleSuspension）・`apps/desktop`（型同期・基本表示）の垂直スライスを確定させる |
| **PR 2** | **残りの標準 DSP 4 機能**（`transient_shaper` `#8` / `filter` `#9` / `delay` `#13` / `phaser`・`flanger` `#14`）                                                                                  | `filter` の ZDF-SVF＋OS Drive＋`mix.automation` 連携、`delay` の BPM 音価同期・ループ内 EQ・ダッキングなど時間軸が絡む自作 DSP を完走させる                                                                                                                                                                                |
| **PR 3** | **Airwindows MIT バックエンド統合**（`clipper` `#4` / `saturator` `#6`・`#10` / `compressor(character)` `#7` / `bitcrusher` `#10` / `reverb` `#11`・`#12` / `chorus` `#14`）＋ MIT ライセンス表記 | 9 アルゴリズムを一括移植する（聴感検証を分けたい場合は「質感・ダイナミクス 6 種」と「空間・モジュレーション 3 種」の 2 PR に分割可）                                                                                                                                                                                       |

### `creation`（1 PR）

- ZL Equalizer（`#2`）/ Xfer OTT（`#7`）の導入、既存 Sonalloy プリセットの聴き比べ検証、`riffra` 側 PR 完了後の `composition` / `audio-plugins` スキル切り替え。

### 詳細設計・実装の必須要件（プロ品質の担保）

各 PR の詳細設計・実装では以下を必須要件として満たす。

#### 1. 演算精度・ゲイン・パラレル処理

- **内部精度**：音声処理は 32-bit float 以上、フィルター状態（IIR / SVF の遅延器・係数）は **64-bit float（`f64`）** で計算し、低域の丸め誤差やノイズを防ぐ。
- **ヘッドルーム**：エフェクト間でハードクリップさせず float ヘッドルームを保つ（意図的なクリップは `clipper` と `meta.master` のみ）。
- **Dry/Wet と Output Trim**：歪み・コンプ・飽和・モジュレーション系にはパラレル用 `mix`（0〜100%）と `output_db`（メイクアップ／トリム）を標準装備する。

#### 2. 非線形処理・変調の品質

- **エイリアシング対策**：自作の非線形処理（`filter` の Drive 等）は **2x〜4x オーバーサンプリング**等により高域の折り返しノイズを抑える。
- **Airwindows 移植は原典に忠実に行う**：コア計算を独自アレンジせず原典そのまま移植し、`overallscale`（サンプルレート補正）・デノーマル対策・物理パラメータへのラップ整理に徹する。
- **変調に強いフィルター**：オートメーションで動かす `filter`（`#9`）は Direct Form Biquad ではなく **ZDF-SVF（`juce::dsp::StateVariableTPTFilter` 等）** を採用し、急激な周波数・レゾナンス変化でも発散させない。
- **スムージング**：全パラメータ変更および `mix.automation` に **10〜20ms 程度のスムージング**を入れ、クリック音・ジッパーノイズを防ぐ。

#### 3. ステレオ整合性とミキシング必須仕様

- **ステレオリンク**：ダイナミクス系（`compressor` / `transient_shaper` / `clipper` 等）は L/R のゲインリダクションをリンクさせ、定位のフラつきを防ぐ。
- **`utility`（`#5`）**：`mono_below_hz` は位相崩れを防ぐクロスオーバー（`LinkwitzRileyFilter` 24 dB/oct 等）で低域の Side 成分のみを落とす。
- **`eq`（`#1`）**：HPF/LPF はスロープ選択（12 / 24 dB/oct）に対応する。
- **`compressor(clean)`（`#3`）**：**内蔵サイドチェイン HPF** と **外部サイドチェイン入力** に対応し、アタック／リリースは自然な指数カーブで設計する。
- **`delay`（`#13`）**：HPF/LPF は **フィードバックループ内** に配置し、ダッキングはドライ信号エンベロープ連動で原音発音中のみウェットを下げる。
- **`reverb` ラッパー（`#11` / `#12`）**：Airwindows 原典（`kPlateA` / `Galactic3`）の前後を Riffra 側でラップし、**前段 Pre-Delay（ms）** と **後段 HPF/LPF** を標準装備する。

#### 4. AI 制御性と自動検証

- **安全なデフォルトと物理単位**：全パラメータは物理単位（Hz / dB / ms / 音価 / %）と安全なレンジ制約を持ち、挿した直後に無音・爆音にならない音楽的なデフォルト値を設定する。Airwindows の内部 `0.0〜1.0` パラメータも意味が明確な名前と推奨レンジを定義する。
- **DSP 共通スモークテスト（PR 1 で導入）**：全エフェクトに対し無音・インパルス・サイン波・フルスケールノイズを通し、NaN / Inf / 爆音発散 / DC オフセット / 状態リセット漏れ / オフライン書き出しとリアルタイム再生の一致を自動検証する。
