# Showcase レンダラーと Desktop 統合 設計書

`VisualSnapshot` を消費して音楽を可視化する独立レンダラーパッケージ（`@riffra/visual-renderer`）、第 1 号テーマ `studio-console`、および Riffra Desktop への統合を定義する。

全体構想は [showcase-ui.md](showcase-ui.md)、`VisualSnapshot` の生成規則は [visual-snapshot.md](visual-snapshot.md) を参照。

---

## 1. 目的と責務境界

### 1.1 目的

`VisualSnapshot` を時刻 `t` の純粋関数として描画する独立パッケージを用意し、Riffra Desktop での 60fps リアルタイム再生連動と、HyperFrames でのオフライン 1 フレーム撮影を**同一の描画コード・同一のデータ契約**で動かす。

### 1.2 三層の責務境界（単一真実源）

音楽理論・時間軸展開・データ契約の正本はすべて Rust に一本化し、TypeScript 側へドメイン知識や型定義を二重持ちしない。

| 層                                                        | 所有する責務                                                                                                                                                                             | 所有しないもの                                                                                     |
| --------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| **Rust Runtime**<br>(`crates/riffra-runtime/src/visual/`) | 正準状態・Score からの秒展開、和声（`tonesPc` / `chordRole`）、調（`tonicPc` / `scalePcs`）、`top` 判定、トラック分類、ドラムレーン、`VisualSnapshot` の型正本（`ts-rs` で TS 型を生成） | UI レイアウト、色・発光・アニメーション、フレーム補間                                              |
| **独立レンダラー**<br>(`packages/visual-renderer`)        | `VisualTheme` 契約、`VisualSnapshot` の時刻 `t` クエリ（二分探索）、決定論的減衰・補間、表示グリフ整形（`b`/`#` → `♭`/`♯`）、五度圏角度 `(pc * 7) % 12`、`studio-console` 描画           | 音名パース、スケール定義表、同時発音率などの音楽解析、React・Tauri・Desktop 内部モジュールへの依存 |
| **Desktop シェル**<br>(`apps/desktop`)                    | `Edit ↔ Showcase` 切替、画面枠・クリーン表示、`V` / `H` / `Space` ショートカット、`project.visual-snapshot` の取得、再生ヘッドの 60fps 秒同期、クリックシークの橋渡し                    | 音楽構造の解析、Canvas / SVG のテーマ固有描画                                                      |

### 1.3 範囲

- **含めるもの**: `VisualKey` のピッチクラス出力、`project.visual-snapshot` 命令と `ts-rs` 型生成、独立パッケージ `packages/visual-renderer`（基盤＋`studio-console`、同梱フォント、準備完了を返す `mount`、`9:16` の構図）、Desktop の `Edit ↔ Showcase` 切替と 60fps 再生連動、画面枠・クリーン表示・`Export for Video`（[showcase-video.md](showcase-video.md)）。
- **含めないもの**: 多トラックの `Overlay / Multi-Lane` 切替・ミニアクティビティチップ・カテゴリ手動上書き、特定の動画ツール向けのファイル・関数・テンプレート、2 号機以降のテーマ、既存 `MidiEditorPanel` の書き換え。

---

## 2. 全体データフロー

```mermaid
flowchart LR
    subgraph Rust["crates/riffra-runtime"]
        VIS["visual::snapshot()"]
        CMD["project.visual-snapshot"]
        TSRS["ts-rs 型生成"]
        VIS --> CMD
        VIS -.-> TSRS
    end

    subgraph Pkg["packages/visual-renderer"]
        GEN["src/generated/<br/>VisualSnapshot 型"]
        CORE["src/query.ts · math.ts · format.ts<br/>時刻クエリ・決定論計算・表示整形"]
        THEME["src/themes/studio-console/<br/>第1号テーマ"]
        GEN --> CORE --> THEME
    end

    subgraph Desktop["apps/desktop"]
        API["native/api/project.ts<br/>getVisualSnapshot()"]
        STORE["session/slices/<br/>workspace.ts · transport.ts"]
        VIEW["features/showcase/<br/>ShowcaseWorkspace.tsx"]
        BAR["GlobalControlBar.tsx"]
        API --> VIEW
        STORE --> VIEW
        BAR --> STORE
    end

    TSRS -.-> GEN
    CMD -->|Tauri IPC| API
    THEME -->|import| VIEW
```

---

## 3. Rust Runtime と IPC 契約

### 3.1 `VisualKey` へのピッチクラス出力

五度圏のダイアトニック弧と主音ハイライトを TS 側で音名パースやスケール表を持たずに描けるよう、`VisualKey` に Rust 側で解決済みのピッチクラスを含める。

```rust
#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct VisualKey {
    pub tonic: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tonic_pc: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scale_pcs: Vec<u8>,
}
```

- `tonic_pc`: `MusicalNoteName::new(&occurrence.tonic).ok().map(MusicalNoteName::pitch_class)`（既存の内部計算をそのままシリアライズする）。
- `scale_pcs`: `tonic_pc` と `occurrence.scale` の両方があるとき、そのスケールの構成音をピッチクラス（`0..11`、昇順・重複なし）へ展開して出力する。
  - Score の既知 12 スケール（`ionian`, `dorian`, `phrygian`, `lydian`, `mixolydian`, `aeolian`, `locrian`, `harmonic_minor`, `melodic_minor`, `major_pentatonic`, `minor_pentatonic`, `whole_tone`）の半音オフセット定義は Rust 側に一元化する（`crates/riffra-runtime/src/score/` のスケール定義と共有し、二重定義しない）。
  - Score のカスタム `scale_definitions` が使われている場合は、`LinkedScore::field(&["scale_definitions", scale_name])` の度数配列を `score::syntax::degree` で半音オフセットへ変換して展開する。
  - `scale` が未指定のときは推測せず `scale_pcs` を空（JSON 省略）とする。
- `design/visual-snapshot.md` の `VisualKey` 記載もこれに合わせる。

### 3.2 Control Command: `project.visual-snapshot`

Desktop がファイル書き出しを経由せず `VisualSnapshot` をインメモリで取得する読み取り専用命令を追加する。

| 箇所                                                                  | 内容                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| --------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/riffra-runtime/src/visual/mod.rs`                             | `VisualSnapshot` と配下の型（`VisualTempo`, `VisualMeter`, `VisualBeat`, `VisualSection`, `VisualKey`, `VisualTrack`, `VisualSustain`, `VisualNote`, `VisualDrumLane`, `VisualDrumHit`）および `visual::VisualChord`, `visual::ChordRole`, `visual::TrackCategory` を `pub` にし、`Clone, Debug, Deserialize, Serialize, TS` を derive する。内部計算用の `#[serde(skip)]` フィールドには `#[ts(skip)]` を付与する。`pub(crate) fn snapshot_optional(session: &CreativeSession) -> Option<VisualSnapshot>` を用意し、`entire_arrangement_end_tick(session) == 0` のとき `None` を返す（`export` は `None` のとき従来どおり `"visual export requires a positive-duration clip"` エラーにする） |
| `crates/riffra-runtime/src/api/table.rs`                              | `project` 群、`ProjectExportVisual` の次に追加:<br>`ProjectVisualSnapshot = "project.visual-snapshot" (EmptyParams) -> VisualSnapshot, project;`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `crates/riffra-runtime/src/api/output.rs`                             | `ControlOutput` に `VisualSnapshot(Option<crate::visual::VisualSnapshot>)` を追加                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `crates/riffra-runtime/src/dispatcher/project.rs` / `host/project.rs` | `ProjectCommand::ProjectVisualSnapshot(_)` で `crate::visual::snapshot_optional(&session)` を呼び、`ControlOutput::VisualSnapshot(...)` を返す                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `crates/riffra-runtime/src/api/table.rs`（テスト）                    | `every_command_exposes_a_deterministic_params_schema` のコマンド数を更新                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |

### 3.3 `ts-rs` による単一型生成

`VisualSnapshot` の TypeScript 型を手書きで二重定義しない。

| 箇所                                  | 内容                                                                                                                                                                                               |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/desktop/src-tauri/src/types.rs` | 既存の `../src/model/generated` への出力に加え、`../../../packages/visual-renderer/src/generated` へ `VisualSnapshot::export_all(&visual_cfg)` を実行する（`with_large_int("number")` を共通適用） |
| `scripts/gen-barrel.js`               | `apps/desktop/src/model/generated/index.ts` に加え、`packages/visual-renderer/src/generated/index.ts` のバレルファイルも生成する                                                                   |

`VisualSnapshot::export_all` は `VisualSnapshot` が参照する型だけを出力するため、`packages/visual-renderer/src/generated/` には Desktop や Tauri 固有の型は一切混入しない。`npm run gen:types` 1 回で両パッケージの型が常に一致する。

### 3.4 Desktop Native API

| 箇所                                               | 内容                                                                                                                                                   |
| -------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `apps/desktop/src/native/api/project.ts`           | `ProjectApi` に `getVisualSnapshot(): Promise<VisualSnapshot \| null>` を追加（`dispatchControl({ command: 'project.visual-snapshot', params: {} })`） |
| `apps/desktop/src/native/preview/preview-api.ts`   | `reads` に `getVisualSnapshot: async () => null` を追加                                                                                                |
| `apps/desktop/src/test/support/fake-native-api.ts` | `getVisualSnapshot` の既定応答を `null` にして追加                                                                                                     |

---

## 4. 独立パッケージ `packages/visual-renderer`

### 4.1 パッケージ構成とワークスペース整合

```text
packages/visual-renderer/
├── package.json              # name: "@riffra/visual-renderer", type: "module"。依存はフォント（fontsource）のみ
├── tsconfig.json             # strict, ES2023 + DOM, React なし
├── vite.config.ts            # ESM ライブラリビルド設定 + Vitest 設定
└── src/
    ├── generated/            # ts-rs 自動生成（手編集禁止）
    │   ├── VisualSnapshot.ts
    │   └── index.ts
    ├── index.ts              # 公開 API の再エクスポート
    ├── types.ts              # ColorMode, VisualLayout, ViewState, VisualTheme
    ├── format.ts             # 表示グリフ整形（b/# → ♭/♯）、MIDI 音名ラベル
    ├── math.ts               # 決定論的減衰・五度圏の位置
    ├── query.ts              # 二分探索クエリ、リズム行の導出
    ├── themes/
    │   └── studio-console/
    │       ├── index.ts
    │       ├── styles.ts
    │       ├── fonts.ts               # 同梱フォントの @font-face と読み込みの指定
    │       ├── tokens.ts              # デザイントークン（色相・基盤・部品の 3 層）
    │       ├── piano-roll.ts          # タイムライン Canvas の DOM・キャッシュ・クリックシーク
    │       ├── piano-roll-canvas.ts   # タイムライン 1 フレームの描画（帯の配置・鍵盤・ノート・CC64・再生ヘッド）
    │       ├── canvas-shapes.ts       # 時間軸と Canvas の図形ヘルパー
    │       ├── chord-lane.ts
    │       ├── drum-lanes.ts
    │       ├── lit-block.ts           # ノートとドラム打点に共通の、再生ヘッド通過時の発光
    │       ├── key-display.ts
    │       ├── circle-of-fifths.ts
    │       └── color-key.ts
    └── __tests__/
        ├── format.test.ts
        ├── math.test.ts
        ├── query.test.ts
        └── studio-console.test.ts
```

#### ルート設定との整合

| ファイル                                                                                                      | 変更内容                                                                                                                                                                                                                                                                                                                                   |
| ------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| [package.json](file:///C:/svc/runtimes/riffra/package.json)                                                   | `"workspaces": ["apps/desktop", "packages/*"]`。`lint:ts` の対象に `packages/visual-renderer` を含め、`check` / `typecheck` / `test` で `@riffra/visual-renderer` も検証する                                                                                                                                                               |
| [apps/desktop/package.json](file:///C:/svc/runtimes/riffra/apps/desktop/package.json)                         | `dependencies` に `"@riffra/visual-renderer": "*"` を追加                                                                                                                                                                                                                                                                                  |
| [packages/visual-renderer/package.json](file:///C:/svc/runtimes/riffra/packages/visual-renderer/package.json) | `main` / `types` / `exports` を `src/index.ts` に向け、Desktop の test / dev / typecheck がビルド済み `dist` に依存しないようにする。`npm run build` は外部の動画ツールなど向けの ESM バンドルと型宣言を `dist` に生成する。フォントは `?url` で読み込んだものが `index.js` に埋め込まれ、実行ファイルは `dist/index.js` の 1 つで完結する |
| [eslint.config.js](file:///C:/svc/runtimes/riffra/eslint.config.js)                                           | `packages/visual-renderer/dist` と `packages/visual-renderer/src/generated` を `ignores` に追加。`packages/visual-renderer/src/**` に対して `react` / `react-dom` / `@tauri-apps/*` / `@/*` の import を禁止する `no-restricted-imports` を設定                                                                                            |
| [knip.json](file:///C:/svc/runtimes/riffra/knip.json)                                                         | `packages/visual-renderer/src/generated/**` を無視対象に追加し、workspace 構成が `npm run knip` を通る状態を維持                                                                                                                                                                                                                           |

> [!NOTE]
> `packages/visual-renderer` のスタイルは外部の動画ツール単体の読み込みでも動作するよう Desktop の `tokens.css` に依存させず、テーマ内のスコープ付き `<style>`（または Shadow DOM）として自己完結させる。Desktop 側の UI クローム（切替バー・Empty State 等）のみが `tokens.css` と [stylelint.config.js](file:///C:/svc/runtimes/riffra/stylelint.config.js) に従う。

### 4.2 公開インターフェース（`types.ts`）

`VisualSnapshot` は `src/generated/` からそのまま re-export する。

```ts
import type { VisualSnapshot } from './generated';

export type ColorMode = 'harmony' | 'velocity' | 'track';
export type VisualLayout = '16:9' | '9:16' | 'free';

export interface ViewState {
  colorMode: ColorMode;
  layout?: VisualLayout;
  /** ピアノロール等のクリックシークを親へ通知する任意のコールバック。 */
  onSeek?: (timeSec: number) => void;
  /** テーマ内の色分け切替を親へ通知する任意のコールバック。 */
  onColorModeChange?: (mode: ColorMode) => void;
}

export interface VisualTheme {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  readonly supportedLayouts: readonly VisualLayout[];
  /**
   * Builds the theme inside `container`. The promise resolves once the fonts
   * are loaded and the timeline has been measured, so the next `render` draws
   * final pixels.
   */
  mount(container: HTMLElement, snapshot: VisualSnapshot): Promise<void>;
  updateSnapshot?(snapshot: VisualSnapshot): void;
  render(snapshot: VisualSnapshot, timeSec: number, state: ViewState): void;
  unmount(): void;
}
```

### 4.3 共通純粋関数（`format.ts`, `math.ts`, `query.ts`）

ドメイン解析ではなく、**描画と時刻参照に必要な純粋関数**だけを置く。

1. **表示整形（`format.ts`）**
   - `formatMusicSymbol(text: string): string`: 表示用に ASCII 臨時記号 `b` / `#` を `♭` / `♯` へ置換する（例: `bVImaj7(#11)` → `♭VImaj7(♯11)`、`Bbmaj7` → `B♭maj7`）。ローマ数字・アルファベット本体を壊さないトークン規則で変換する。
   - `midiToLabel(midi: number): string`: ドラムレーンで `label` が無いときの補助表示（例: `C2`）。
   - `formatScaleLabel(scale: string): string`: 調の旋法名の表示（`ionian` → `Major`、`aeolian` → `Minor`、ほかは `harmonic_minor` → `Harmonic Minor` のように単語ごとに大文字化）。

2. **決定論的幾何・減衰（`math.ts`）**
   - **厳守事項**: `Math.random()`、`Date.now()`、`performance.now()`、フレーム間の累積変数、CSS `transition` / `animation` を一切使わない。
   - `circleOfFifthsIndex(pc: number): number`: `(((pc % 12) + 12) % 12 * 7) % 12`（`C = 0` が 12 時、時計回り 30° 刻み）。
   - `expDecay(dt: number, rate: number): number`: `dt >= 0 ? Math.exp(-dt * rate) : 0`。
   - `circleOfFifthsAngle(pc: number): number`: `-Math.PI / 2 + circleOfFifthsIndex(pc) * (Math.PI / 6)`。
   - `shortestAngle(fromRad, toRad)` / `lerpAngle(fromRad, toRad, t)`: 2 つの角度の最短方向の差と、その方向への補間。
   - `easeOutCubic(t: number): number`: `1 - (1 - clamp01(t)) ** 3`。

3. **時刻クエリとリズム行の導出（`query.ts`）**
   - すべて昇順配列への二分探索（`O(log N)`）で実装する。
   - `findTempoAt(snapshot, timeSec)`: `t <= timeSec` の最後のテンポ。
   - `findSectionAt(snapshot, timeSec)`: 鳴っているセクション（無ければ `null`）。
   - `findChordIndexAt(snapshot, timeSec)`: `startSec <= timeSec` の最後のコードの位置（無ければ `-1`）。終わったコードも返すので、鳴っているかは `endSec` で判定し、直前のコードは 1 つ前の位置で引く。
   - `findFirstAtOrAfter(items, timeSec)`: `t >= timeSec` の最初の要素の位置。拍とリズム行の打点の走査開始に使う。
   - `derivePulseLanes(snapshot)`:
     - `snapshot.drumLanes.length > 0` のとき: `drumLanes` をそのまま使う（表示名は `label`、無ければ該当 Track 名＋`midiToLabel(pitch)`）。
     - `snapshot.drumLanes.length === 0` のとき: 非ドラムトラックの発音時刻から決定論的にリズム行を構成する。
       - 非ドラムトラックが **1 本** の場合: `MELODY`（`note.top === true`）／`ACCOMP`（`note.top === false`、存在時のみ）／`PEDAL`（`sustain[].startSec`、存在時のみ）。
       - 非ドラムトラックが **複数本** の場合: `bass` / `chords` / `arp` / `lead` / `vocal` の優先順で最大 4 トラックの発音打点を 1 レーンずつ並べる。

---

## 5. 第 1 号テーマ `studio-console`

> [!IMPORTANT]
> 本セクションは **情報要素・振る舞い・決定論的制約・描画品質** を定義する。**具体的な配色・発光強度・余白比率・線幅・タイポグラフィの細部は固定しない。** 実装者がスタジオ機材調の上質さと「見て気持ちいい」リッチな発光・軌跡表現を追求し、後から実画面を見て細部を調整しやすいよう、ビジュアル定数をテーマ内の一箇所（`tokens.ts`）に集約し、`styles.ts`・Canvas・SVG はそこを参照すること。テーマは Desktop の CSS 変数を参照せず、単体で同一の描画になるようにする。
>
> `tokens.ts` のトークンは 3 層に分け、各層は上の層だけを参照する。
>
> 1. **色相**: RGB の生の色。ファイル外へ出さない。
> 2. **基盤**: 面・文字・線・アクセント・トラック色・ハーモニー色など、テーマ全体で共有する役割名の色。発光するブロックの塗り・縁・発光・芯は、色相から 1 つの規則（`glowColor`）で導く。
> 3. **部品**: タイムライン・五度圏・操作部品など、1 部品の配色・寸法・動き。基盤と同じ役割の色は基盤のトークンを参照し、同じ色を書き直さない。
>
> 表示文言（凡例のラベルなど）はトークンに置かず、それを描く部品に置く。

### 5.1 必須コンポーネントと振る舞い

**フォント**: Desktop と外部の動画ツールで同じ字形にするため、テーマが使うフォントをレンダラーに同梱する（`fonts.ts`）。名前は利用者の環境の同名のフォントと衝突しないよう `Riffra` を前に付ける。

| ファミリー名            | 元                                                             | 範囲             |
| ----------------------- | -------------------------------------------------------------- | ---------------- |
| `Riffra Inter`          | `@fontsource-variable/inter`（Latin、weight 100–900）          | 本文・ラベル     |
| `Riffra JetBrains Mono` | `@fontsource-variable/jetbrains-mono`（Latin、weight 100–800） | 数値・鍵盤ラベル |
| `Riffra Music`          | `@fontsource/noto-music`（`U+2669-266F`）                      | `♭` `♮` `♯`      |

Inter と JetBrains Mono の Latin には `♭` `♯` が無いため、臨時記号は `Riffra Music` で描く。Latin 以外の文字は表示する環境の `sans-serif` / `monospace` に任せる。`mount` は、`document.fonts.load` で 3 つの読み込みを待ってからタイムラインを描き直し、最初の `ResizeObserver` の測定を待って解決する。解決前に `unmount` されても解決し、描画はしない。

**`9:16` の構図**: 縦型動画は、配信アプリが画面の上端と下端に自分の表示を重ねる。`9:16` では 1080 × 1920 を基準に、上から 96px と下から 240px を空け、その間を使い切る。テーマ全体を `zoom: 1.5` で描いて文字をスマートフォンで読める大きさにし、上に調・五度圏・色の凡例を中央の縦軸に並べ、残りの高さいっぱいにタイムラインを置く。`.sc-root` は `container-type: size`、本体は `.sc-frame` で包み、`.sc-root[data-layout="9:16"] .sc-frame` に `margin-top: 5cqh; margin-bottom: 12.5cqh;` を与える（`zoom` した `.sc-root` の中で測るので物理の寸法になる）。タイムラインの Canvas の実ピクセルは `devicePixelRatio × currentCSSZoom` で作る。空けた領域はテーマの面の色のままにする。`16:9` と `free` の配置は変えない。テーマはヘッダー（曲名・セクション・BPM）を持たない。

1. **タイムライン（Canvas 2D）**
   - 上から、小節番号のルーラー・コードレーン・ピアノロール・CC64 サブレーン・リズム行の帯を 1 枚の Canvas に重ね、すべて同じ時間軸で再生ヘッドを基準にスクロールさせる。小節線と拍線は全帯を貫く。
   - 左端の溝（ガター）に、ピアノロールの帯では鍵盤、リズム行の帯では行名を置く。
   - **コードレーン**: 各コードを `startSec`〜`endSec` の幅のブロックとして描く。小節線とコードの区切りが揃うので、コードの長さと小節の関係がそのまま見える。
     - `degree` があるときは `formatMusicSymbol(degree)` を主役、`formatMusicSymbol(symbol)` を補足。`degree` が無いときは `formatMusicSymbol(symbol)` を主役。
     - 鳴っているコードのブロックを強調し、下線で区間内進行率を表示する。左端がガターの下へ流れたブロックは、ラベルをガターの右へ寄せて読めるままにする。
     - コードが無い曲ではレーンを描かず、ノート領域を広げる。
   - **ピアノロール**:
     - 全非ドラムノートの最小〜最大 MIDI に上下余白を足した自動フィット音域（ノートが無ければ C3〜C6 等の既定範囲）。
     - オクターブ基準線と黒鍵の帯。
     - 色分け 3 モード（`harmony` / `velocity` / `track`）の明確な視覚差。
     - **発音演出**: 再生ヘッド通過中のアタック発光（グロウ）、持続中の輝きと縁取り、再生ヘッド上の閃光、通過後の残像をすべて `timeSec` からの純粋関数で描画する。リズム行の打点も同じ演出を共有し、再生ヘッドとの重なり方をノートと一致させる。
     - **ソロ楽器の主旋律強調**: 非ドラムトラックが 1 本かつ `note.top === false` のノートが存在するとき（Rust 側が計算済みの `top` フラグをそのまま利用）、`top === true` のノートと高ベロシティ音をわずかに明るく・太く描く。
   - **CC64 サブレーン**: 非ドラムトラックの `sustain` 区間を描く。
   - **リズム行**: `derivePulseLanes` の各行を縦に並べ、打点を発音時刻の位置に置く。打点は 16 分音符幅を基本とし、縦より細くならないよう幅を確保する。16 分音符の間隔が詰まる表示幅では打点を縮めて、隣と重ならないようにする。`accent` は色と強調で区別する。行名はガターに置き、行を交互に淡く塗り分ける。
   - **クリックシーク**: `state.onSeek` が指定されているとき、クリック X 座標に対応する `timeSec`（`0..durationSec` へクランプ）を通知する。
2. **サイドカラム**
   - タイムラインの右にカラムを置き、上から調の表示・五度圏・色の凡例を並べる。カラムの幅はテーマ全体の幅に比例させ、文字が潰れない下限と、タイムラインを削りすぎない上限で止める。五度圏はカラムの幅いっぱいに描き、背の低い画面では凡例が収まるよう高さに合わせて縮める。`9:16` ではタイムラインの上に置き、調の表示・五度圏・色の凡例（横並び・中央揃えで折り返し）を中央の縦軸に並べる。
   - タイムラインとサイドカラムはパネルで囲まず、1 枚の面を細い線で区切る。テーマの要素はホストの全体スタイル（`svg` や `select` の既定寸法など）に左右されないよう、寸法をテーマのスタイルで明示する。
3. **調の表示**
   - 鳴っているセクションの `key` を、主音（大きく）とスケール名で示す。`key` が無いセクションでは表示しない。
4. **五度圏（Circle of Fifths）**
   - 12 枚の扇形を輪に並べ、`C` を常に 12 時に固定する（アルファベット表記）。
   - **調**: 現在キーのスケール音（`section.key.scalePcs`）の扇形を、無彩色でわずかに持ち上げるだけにとどめ、コードの形より目立たせない。主音（`tonicPc`）は輪の内側の小さな点で示す。
   - **コードの形**: 鳴っているコードの構成音（`tonesPc`）を輪の内側の頂点に置き、五度順に線で結んだ多角形として描く。コードの種類ごとに形が決まるので、形でコードの性格が読める。根音と構成音は色で分けず、根音の頂点だけを大きな点と輪で示す。構成音の音名は形と同じ色にする。
   - **中央**: 鳴っているコード（`degree` があれば主役、`symbol` を補足）。線が文字を横切っても読めるよう、背景色の縁取りを付ける。長い名前は文字を縮める。
   - **動き**（すべて `timeSec` からの純粋関数。CSS の transition / animation・外部ライブラリ・フレーム間の状態は使わない）:
     - コードが替わると、新しいコードの各頂点が直前のコードの最も近い頂点から輪に沿って滑り、新しい形に組み変わる（`chord.startSec` からの経過で `easeOutCubic` 補間、角度は `lerpAngle` で最短方向）。直前に無音があったときは、形が中心から広がって現れる。
     - コードの頭で線が太く光り、根音の輪から波紋が一つ広がって消える（`expDecay`）。
     - 拍ごとに頂点がわずかに脈打つ（直前の拍からの経過の `expDecay`）。
     - コードが終わって次のコードが無いときは、形が減衰して消える。
     - 転調すると、調の扇形の持ち上げと主音の点が、`section.startSec` からの経過で新しい調へ移る。
5. **色の凡例**
   - 現在の色分けモードの凡例（`track` はトラック名、`harmony` は和声上の役割、`velocity` は強弱の段階）。
   - 見出しは色分けモードの選択欄を兼ねる。`state.onColorModeChange` が無いとき（動画書き出しなど）は選択欄を出さず、凡例だけを描く。

### 5.2 技術品質基準

- **高 DPI**: Canvas は `devicePixelRatio` を適用して鮮明に描く。
- **リサイズ**: `ResizeObserver` でコンテナサイズ変化に追従する。
- **軽量な更新**: 60fps の `render()` 内で DOM ツリーを再生成しない。Canvas は直接再描画、DOM/SVG は `mount()` で生成した要素の属性・テキストのみ更新する。

---

## 6. Riffra Desktop 統合

### 6.1 モード切替とレイアウト

- **Edit モード**: 既存の `AppBodyLayout`（ブラウザー・タイムライン・インスペクター・下部の編集面）をそのまま維持する。
- **Showcase モード**: `GlobalControlBar`・`NoticeBar`・`WorkspaceWait`・`CommandPalette`・`ToastStack` を残したまま、作業領域を全幅の `ShowcaseWorkspace` へ切り替える。`GlobalControlBar` では取り消し・やり直しの位置に枠・クリーン表示・書き出しの操作を置く。クリーン表示（`H`）のときは `GlobalControlBar` と `NoticeBar` も隠し、`WorkspaceWait` と `ToastStack` だけを残す。
- **画面枠**: `Fit` は作業領域いっぱいに描く。`16:9` は 1920 × 1080、`9:16` は 1080 × 1920 の寸法でテーマを組み、作業領域に収まる最大の倍率で `transform: scale()` して中央に置く。テーマの `layout` は枠に従う。色分けの選択欄は `Fit` のクリーン表示でないときだけ出す。クリーン表示を戻すのは画面右上の `Exit clean display` ボタン（ポインターが動いたときだけ現れる）・`H`・`V`。
- Audio Engine・Transport は影響を受けないため、**再生を止めずに** `Edit ↔ Showcase` を往復できる。

### 6.2 状態管理

#### `apps/desktop/src/session/slices/workspace.ts`

```ts
export type WorkspaceViewMode = 'edit' | 'showcase';
```

```ts
export type ShowcaseFrame = 'free' | '16:9' | '9:16';
```

`WorkspaceSlice` に追加（初期値: `viewMode: 'edit'`, `showcaseColorMode: 'track'`, `showcaseFrame: 'free'`, `showcaseClean: false`）:

- `viewMode: WorkspaceViewMode`
- `showcaseColorMode: ColorMode`
- `showcaseFrame: ShowcaseFrame`
- `showcaseClean: boolean`
- `setViewMode(mode: WorkspaceViewMode): void`（`edit` へ移るとき `showcaseClean` も `false` にする）
- `toggleViewMode(): void`
- `setShowcaseColorMode(mode: ColorMode): void`
- `setShowcaseFrame(frame: ShowcaseFrame): void`
- `setShowcaseClean(clean: boolean): void`

一度切り替えた後は Host 再接続・Project 切替・`workspace.reset()` で初期化しない。ユーザーが表示設定を変えるまで維持する。クリーン表示が効いているかは `selectShowcaseClean`（`viewMode === 'showcase' && showcaseClean`）の 1 か所で判定する。

#### `apps/desktop/src/session/slices/transport.ts`

`displayTick` は 250ms スロットリングされるため 60fps 描画には使わない。`TransportSlice` に現在再生位置を秒で返すオンデマンド関数を追加する:

```ts
currentSeconds(timebase: ProjectTimebase): number;
```

- `anchor.playing` が `true`: `ticksToSeconds(anchor.tick, timebase) + (performance.now() - anchor.at) / 1000`
- それ以外: `ticksToSeconds(anchor.tick, timebase)`

これにより、`runtime.ts` と `ShowcaseWorkspace` の `requestAnimationFrame` の順序差による 1 フレーム遅延を防げる。

### 6.3 UI 導線とショートカット

| 箇所                                                                                                                                | 内容                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| ----------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [apps/desktop/src/app/layout/GlobalControlBar.tsx](file:///C:/svc/runtimes/riffra/apps/desktop/src/app/layout/GlobalControlBar.tsx) | 上部バーに `Edit` / `Showcase` の切替をアイコンボタン 2 つで追加（`aria-label`・`aria-pressed`、ツールチップに `V` を併記）。表示切替は Host に依存しないため、プロジェクト切替中も操作できる。Showcase のあいだは取り消し・やり直しの位置に `ShowcaseControls`（枠 `Fit` / `16:9` / `9:16`（共通の切替部品 `controls.segmented`）・クリーン表示・`Export for Video`）を出す。左の列は内容より狭まらず、プロジェクト選択が先に縮む                                                                                                                                                                                                                                                                                                                      |
| [apps/desktop/src/app/AppShell.tsx](file:///C:/svc/runtimes/riffra/apps/desktop/src/app/AppShell.tsx)                               | `viewMode === 'showcase'` のとき `AppBodyLayout` の代わりに `ProjectBoundRegion` 内の `ShowcaseWorkspace` を表示。Command Palette に `Switch to Showcase` / `Switch to Edit` と、Showcase のあいだだけ `Clean display` を追加。クリーン表示のときは `GlobalControlBar` と `NoticeBar` を描かない                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| [apps/desktop/src/app/hooks/useAppShortcuts.ts](file:///C:/svc/runtimes/riffra/apps/desktop/src/app/hooks/useAppShortcuts.ts)       | `onKey` の先頭（Host の準備・Workspace Wait の判定より前）で、`event.code` が `KeyV` の修飾キーなし（`!event.defaultPrevented && !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey && !event.repeat && !typing`）で `state.workspace.toggleViewMode()` を実行。また `viewMode === 'showcase'` のとき、同じ条件で `event.code` が `KeyH` なら `showcaseClean` を反転する（日本語 IME が有効でも働く）。さらに `viewMode === 'showcase'` かつ `!event.defaultPrevented && !typing` の `Space` で `state.transport.togglePlayback()` を実行（Showcase 中は `EditorWorkspace` がアンマウントされるため）。フォーカス中の `button` / `a` / `input` / `select` / `textarea` / `[role="button"]` はブラウザの押下を優先し、Space を奪わない |

#### PC キーボード演奏との優先順位

`useMusicalTyping` / `useDrumPads` は `window` の **capture phase**（`addEventListener('keydown', ..., true)`）で演奏キーを受け取り `event.preventDefault()` で消費する。`useAppShortcuts` は bubble phase で `event.defaultPrevented` を確認して早期リターンするため、余計な共有状態を増やさずに「演奏キーがショートカットに勝つ」規約（[docs/ui-design.md](file:///C:/svc/runtimes/riffra/docs/ui-design.md) §7）を確実に満たせる。

### 6.4 `ShowcaseWorkspace` の実装

配置: `apps/desktop/src/features/showcase/`

- `ShowcaseWorkspace.tsx`
- `ShowcaseWorkspace.module.css`（Desktop 側クロームのみ。`tokens.css`・Stylelint 準拠）
- `ShowcaseControls.tsx`（上部バーの枠・クリーン表示・書き出し。見た目は `GlobalControlBar.module.css` と共通の切替部品 `controls.segmented`）
- `CleanDisplayExit.tsx` / `CleanDisplayExit.module.css`（クリーン表示から戻るボタン）
- `hooks/useVisualSnapshot.ts`
- `hooks/useVisualExport.ts`（`Export for Video` の処理）

#### データ同期とライフサイクル

- **Showcase 表示中のみ** `api.getVisualSnapshot()` を呼ぶ（Edit モード中の編集負荷を増やさない）。
- 再取得トリガー: `hostGeneration`、`activeProjectId`、`sessionId`、`canonical.sequence` の変化。
- `useSessionRead` で scope 内の in-flight read を共有し、古い応答は反映しない。
- 新しい snapshot が届くまで前の snapshot を表示しない。
- Edit に戻ると snapshot は保持せず、次に Showcase を開いたときに取得する。
- `snapshot === null` のとき: 空プロジェクト向けの英語 Empty State を表示する（エラー扱いにしない）。
- テーマ制御:
  - 再生中（`transport.status?.state === 'playing'`）: `requestAnimationFrame` ループで毎フレーム `transport.currentSeconds(timebase)` を渡して `theme.render(snapshot, timeSec, viewState)` を呼ぶ。
  - 停止・一時停止中: rAF を止め、`displayTick`・`snapshot`・`showcaseColorMode`・リサイズ変化時のみ 1 フレーム描画する。
  - `onSeek(timeSec)`: `secondsToTicks(timeSec, timebase)` に変換して `transport.seek(tick)` を呼ぶ。

---

## 7. テスト観点と検証

### 7.1 テスト観点

| 層               | 置き場所                                                            | 確かめること                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| ---------------- | ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Rust Runtime     | `crates/riffra-runtime/src/visual/mod.rs` / `dispatcher/project.rs` | `VisualKey` に既知スケール・カスタム `scale_definitions` の `tonicPc` / `scalePcs` が出力され、スケール未指定時は `scalePcs` が空になること。`project.visual-snapshot` がクリップ有り Project で `Some`、空 Project で `None` を返すこと。`project.export-visual` が `visual.json` とリソースをフォルダへ書き出し、空 Project・既存のフォルダ・リソースの欠落を書き始める前に拒否すること                                                                                                                                                                                                                                                                                             |
| レンダラー基盤   | `packages/visual-renderer/src/__tests__/`                           | `formatMusicSymbol` の臨時記号整形、`circleOfFifthsIndex` / `expDecay` / `lerpAngle` / `easeOutCubic` の境界値、二分探索クエリ（曲頭・曲末・コード空白・セクション境界）、非ドラム曲のリズム行導出                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `studio-console` | `packages/visual-renderer/src/__tests__/studio-console.test.ts`     | `mount` → `render`（複数時刻・色分けモード切替・`key` 欠落・`chords` 空）→ `unmount` が例外なく動き、リスナーが解放されること。スタイルシートが Desktop の CSS 変数を参照しないこと。コードレーンが度数と記号を描き、五度圏がコードの構成音を結んだ形と根音の印を描くこと。リズム行の打点が時刻どおりの位置に描かれること。色の選択欄がホストの許可時だけ出て切替を通知すること。リサイズで Canvas の実ピクセルが更新されること。`mount` の Promise がフォントの読み込みと最初の計測の後で解決し、計測の前に `unmount` されても解決すること。Canvas の実ピクセルが CSS の `zoom` に従うこと。スタイルに 3 つの `@font-face` が入ること。同一入力で DOM と Canvas の出力が一致すること |
| Desktop 統合     | `apps/desktop/src/test/features/showcase/`                          | `GlobalControlBar` ボタンと `V` キーでの `Edit ↔ Showcase` 切替、`Ctrl+V`・入力中・`defaultPrevented` 時は切り替わらないこと、Showcase 中の `Space` 再生トグル（フォーカス中のコントロールには譲る）、上部バーの枠・クリーン表示・書き出しと `H` / `V` によるクリーン表示の切替、枠に応じた `layout` と色分けの選択欄の出し分け、`Exit clean display` ボタン、IME 中の `H`、`Export for Video` が `exportVisual` の後に `master.wav` への `startRenderJob` を呼ぶこと、snapshot のキー変更中に前の描画を残さないこと、Showcase 表示時のみ `getVisualSnapshot` が呼ばれ `null` で Empty State が出ること                                                                               |

### 7.2 検証コマンド

- Rust:
  - `cargo fmt --manifest-path Cargo.toml --all --check`
  - `cargo clippy --manifest-path Cargo.toml -p riffra-runtime --all-targets -- -D warnings`
  - `cargo test --manifest-path Cargo.toml -p riffra-runtime`
- 型生成:
  - `npm run gen:types`
- Renderer パッケージ:
  - `npm run typecheck --workspace @riffra/visual-renderer`
  - `npm run test --workspace @riffra/visual-renderer`
  - `npm run build --workspace @riffra/visual-renderer`
- Desktop / 全体:
  - `npm run check`
  - `npm run lint`
  - `npm run knip`
  - `npx prettier --check <changed files>`
