# Showcase の収録表示と可視化の書き出し 設計書

Riffra Desktop の Showcase を画面収録に使えるようにし、Showcase と同じ映像を外部の動画ツールで作るための書き出しを用意する。

全体構想は [showcase-ui.md](showcase-ui.md)、データ契約は [visual-snapshot.md](visual-snapshot.md)、レンダラーと Desktop 統合は [showcase-renderer.md](showcase-renderer.md) を参照。

---

## 1. 目的と範囲

### 1.1 目的

1. **Showcase で見ている画面と、外部で作った動画を一致させる。** 同じレンダラー・同じフォント・同じ画面寸法で描けるようにする。
2. **動画づくりに要る Riffra の成果物を、Riffra の形のまま渡す。** 可視化データ・それを描くレンダラー・完成 WAV を書き出す。どの動画ツールでどう組むかは Riffra は知らない。
3. **Desktop で収録できる表示を用意する。** 画面枠（`Fit` / `16:9` / `9:16`）とクリーン表示で、そのまま画面収録に使える。

### 1.2 責務の境界

| 主体                                    | 持つもの                                                                                                                           | 持たないもの                                                       |
| --------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------ |
| Riffra（Host・CLI・Desktop）            | `visual.json`・`visual-renderer.js`・フォントのライセンスを 1 つのフォルダに書くこと。完成 WAV の書き出し（既存の `render start`） | 外部ツールの作品フォルダの構成・設定ファイル・コンポジションの規約 |
| レンダラー（`@riffra/visual-renderer`） | 時刻 `t` の純粋関数としての描画、準備完了の通知                                                                                    | 特定の動画ツールのイベントやグローバル変数                         |
| 動画を作る側（利用者・エージェント）    | 書き出したフォルダを自分の作品のどこに置くか、時刻をどう渡すか、音をどう鳴らすか                                                   | —                                                                  |

### 1.3 範囲

| 層                 | 含めるもの                                                                                             |
| ------------------ | ------------------------------------------------------------------------------------------------------ |
| Rust Runtime / CLI | `project.export-visual` をフォルダの書き出しへ置き換える。Showcase 同梱リソースの場所の配線            |
| レンダラー         | フォントの同梱、`mount` の準備完了通知、`9:16` の構図                                                  |
| 同梱リソース       | レンダラーのビルド済みバンドルとフォントのライセンスを `riffra-resources/showcase/` として配布する準備 |
| Desktop            | 画面枠、クリーン表示（`H`）、`Export for Video` ボタン                                                 |
| 文書               | `docs/ui-design.md`、`README.md`、`agents/skills/riffra-headless/SKILL.md`、`design/` の関連箇所       |

含めないもの: 新しいテーマ、多トラックの `Overlay / Multi-Lane` 切替・ミニアクティビティチップ・カテゴリ手動上書き、特定の動画ツール向けのファイル・関数・テンプレート。

---

## 2. 全体の流れ

```mermaid
flowchart LR
    subgraph Riffra
        EV["project export-visual &lt;dir&gt;"]
        RS["render start --output-path &lt;dir&gt;/master.wav"]
        RES["riffra-resources/showcase/<br/>visual-renderer.js · OFL-*.txt"]
    end

    subgraph Out["&lt;dir&gt;（Riffra の書き出し）"]
        VJ["visual.json"]
        JS["visual-renderer.js"]
        LIC["OFL-*.txt"]
        WAV["master.wav"]
    end

    EV --> VJ
    RES -->|コピー| JS
    RES -->|コピー| LIC
    RS --> WAV

    Out -->|利用者・エージェントが自分の作品へ置く| TOOL["外部の動画ツール<br/>（時刻 t ごとに render を呼ぶ）"]
```

- `project export-visual` はファイルをその場で書く命令で、Live Host が無い standalone の CLI でも動く。
- WAV は既存の `render start` が Render Job として書き出す。Desktop の `Export for Video` は 2 つを続けて呼ぶ（§6.5）。

---

## 3. `project.export-visual`

### 3.1 書き出すもの

```text
<path>/
├── visual.json
├── visual-renderer.js
├── OFL-Inter.txt
├── OFL-JetBrainsMono.txt
└── OFL-NotoMusic.txt
```

- `visual.json`: アクティブな Project の `VisualSnapshot`。書式は `serde_json::to_vec_pretty`。
- `visual-renderer.js` と `OFL-*.txt`: `riffra-resources/showcase/` の全ファイルをそのままコピーしたもの（§5）。
- `master.wav` はこの命令では書かない。`render start --output-path <path>/master.wav` で同じフォルダへ書き出せる。

### 3.2 命令の契約

命令の名前・群・結果の型は変えず、params と動きを置き換える。

```rust
ProjectExportVisual = "project.export-visual" (ProjectExportVisualParams) -> VisualExport, project;
```

`crates/riffra-runtime/src/api/params/project.rs`:

```rust
/// Writes the active Project's visual snapshot and the renderer that draws it.
#[derive(Clone, Debug, Deserialize, Serialize, TS, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectExportVisualParams {
    /// Folder to create; it must not exist.
    pub path: PathBuf,
}
```

`crates/riffra-runtime/src/api/output.rs` の `VisualExport { path }` は、作ったフォルダのパスを返す（doc comment を `Folder the visual export was written to.` にする）。

| 箇所                                      | 内容                                                                             |
| ----------------------------------------- | -------------------------------------------------------------------------------- |
| `crates/riffra-runtime/src/api/client.rs` | `ProjectCommand::ProjectExportVisual(params) => resolve_path(&mut params.path)?` |
| `apps/desktop/src/model/generated/`       | `npm run gen:types` で再生成する                                                 |

### 3.3 実装

`crates/riffra-runtime/src/visual/mod.rs` の `export` を置き換える。

```rust
/// Writes the active Project's visual snapshot and the Showcase renderer into a new folder.
///
/// # Errors
///
/// Returns an error when the folder exists, when the Project has no clip to
/// measure, when the Showcase resources are missing, or when a file cannot be
/// written.
pub(crate) fn export(
    session: &CreativeSession,
    showcase_resources_root: &Path,
    params: &ProjectExportVisualParams,
) -> Result<VisualExport, String>
```

手順（検証をすべて済ませてから書き始める）:

1. `params.path` が存在するなら `visual export folder already exists: {path}`。
2. `snapshot_optional(session)` が `None` なら `visual export requires a positive-duration clip`（既存の文言）。
3. `showcase_resources_root.join("visual-renderer.js")` がファイルでないなら `showcase resources are missing: {showcase_resources_root}`。
4. `params.path` を作り（`create_dir_all`）、`visual.json` を書き、`showcase_resources_root` 直下のファイルをすべてコピーする。サブディレクトリは持たないので辿らない。
5. `VisualExport { path: params.path の文字列 }` を返す。

4 の I/O エラーは `could not write visual export: {error}` とする。

### 3.4 呼び出し元

| 箇所                                              | 内容                                                                                |
| ------------------------------------------------- | ----------------------------------------------------------------------------------- |
| `crates/riffra-runtime/src/dispatcher/project.rs` | `crate::visual::export(&canonical.session, &self.showcase_resources_root, &params)` |
| `crates/riffra-runtime/src/host/project.rs`       | `crate::visual::export(&current.session, &state.showcase_resources_root, &params)`  |

### 3.5 Showcase リソースの場所

Host と standalone の Dispatcher の両方に、必須の項目として持たせる。

| 箇所                                            | 内容                                                                                                                                                                                                                                       |
| ----------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `crates/riffra-runtime/src/host/mod.rs`         | `HostConfig` に `/// Resource root containing the shipped Showcase renderer and its font licenses.` `pub showcase_resources_root: PathBuf` を足す。`HostConfig::new` の引数にも足す                                                        |
| `crates/riffra-runtime/src/host/state.rs`       | `HostState` に `pub(super) showcase_resources_root: PathBuf` を足す                                                                                                                                                                        |
| `crates/riffra-runtime/src/host/lifecycle.rs`   | `DawHost::open` で `HostState` を組むとき `config.showcase_resources_root.clone()` を入れる                                                                                                                                                |
| `crates/riffra-runtime/src/dispatcher/mod.rs`   | `HostDispatcher` に `showcase_resources_root: PathBuf` を足し、`HostDispatcher::open(data_root, built_in_instruments_root, showcase_resources_root)` で受け取る                                                                            |
| `apps/cli/src/resources.rs`                     | `pub fn showcase_resources_root() -> Result<PathBuf, String>`。環境変数 `RIFFRA_SHOWCASE_RESOURCES_ROOT` があればそれ（空なら `RIFFRA_SHOWCASE_RESOURCES_ROOT must not be empty`）、無ければ実行ファイルの隣の `riffra-resources/showcase` |
| `apps/cli/src/main.rs`                          | standalone の `Dispatcher::open` に `resources::showcase_resources_root()?` を渡す                                                                                                                                                         |
| `apps/cli/src/serve.rs`                         | `HostConfig::new` に `resources::showcase_resources_root()?` を渡す                                                                                                                                                                        |
| `apps/desktop/src-tauri/src/lib.rs`             | `resource_dir()/riffra-resources/showcase` を `EmbeddedHostSettings.showcase_resources_root` に入れる                                                                                                                                      |
| `apps/desktop/src-tauri/src/host_connection.rs` | `EmbeddedHostSettings` に同名の項目を足し、`HostConfig` へ渡す                                                                                                                                                                             |
| テストの構築箇所                                | `HostConfig` と `Dispatcher::open` を組むテスト（`riffra-runtime`・`apps/cli`・`host_connection.rs`）は一時ディレクトリを渡す。`export-visual` を確かめるテストだけが、そこへ `visual-renderer.js` を置く                                  |

- リソースが無くても Host と CLI は起動する。無いことは `project.export-visual` の実行時に §3.3 の 3 で知らせる。
- リポジトリから `cargo run -p riffra-cli` で動かすときは、`RIFFRA_SHOWCASE_RESOURCES_ROOT` に `apps/desktop/src-tauri/resources/showcase` を指定する（§5 の準備で作られる）。

### 3.6 CLI と MCP

| 箇所                        | 内容                                                                                                                                                                                                                                                                                                       |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/cli/src/args.rs`      | `ProjectExportVisualArgs` を `/// Folder to create; it must not exist.` `pub path: PathBuf`（位置引数）に置き換え、`ProjectExportVisualParams { path }` へ変換する                                                                                                                                         |
| `apps/cli/src/mcp/tools.rs` | `project` ツールの説明文の `export_visual writes the active Project's visual snapshot as JSON` を `export_visual writes the active Project's visual snapshot and the renderer that draws it into a new folder; render the master audio into the same folder with render start and outputPath` に置き換える |

```bash
riffra --attach project export-visual ./my-song-visual
riffra --attach render start --output-path ./my-song-visual/master.wav --wait
```

---

## 4. レンダラー（`packages/visual-renderer`）

### 4.1 フォントの同梱

Desktop と外部の動画ツールで同じ字形にするため、テーマが使うフォントをレンダラーに同梱する。名前は利用者の環境にある同名のフォントと衝突しないよう `Riffra` を前に付ける。

| ファミリー名            | ファイル                                                                           | 範囲                   |
| ----------------------- | ---------------------------------------------------------------------------------- | ---------------------- |
| `Riffra Inter`          | `@fontsource-variable/inter/files/inter-latin-wght-normal.woff2`                   | Latin、weight 100–900  |
| `Riffra JetBrains Mono` | `@fontsource-variable/jetbrains-mono/files/jetbrains-mono-latin-wght-normal.woff2` | Latin、weight 100–800  |
| `Riffra Music`          | `@fontsource/noto-music/files/noto-music-music-400-normal.woff2`                   | `U+2669-266F`（♭ ♮ ♯） |

- Inter と JetBrains Mono の Latin には `♭` `♯` が無いため、コード名の臨時記号は `Riffra Music` で描く。
- 3 つを `packages/visual-renderer/package.json` の `dependencies` に足す（`@fontsource-variable/inter`・`@fontsource-variable/jetbrains-mono`・`@fontsource/noto-music`、いずれも OFL-1.1）。
- 新しいファイル `src/themes/studio-console/fonts.ts` に、`?url` で読み込んだ 3 ファイルの `@font-face` 宣言 `STUDIO_CONSOLE_FONT_FACES` と、読み込みを待つ指定 `STUDIO_CONSOLE_FONT_LOADS: readonly { font: string; text?: string }[]` を置く。
  - `Riffra Music` の `@font-face` には `unicode-range: U+2669-266F` を付ける。
  - 読み込みの指定は `{ font: "600 13px 'Riffra Inter'" }`、`{ font: "500 10px 'Riffra JetBrains Mono'" }`、`{ font: "400 13px 'Riffra Music'", text: '♭♯' }` の 3 つ。`unicode-range` のあるフォントは対象の文字を渡さないと読み込まれないため、`Riffra Music` だけ `text` を持つ。
- `styles.ts` は `STUDIO_CONSOLE_FONT_FACES` を `STUDIO_CONSOLE_STYLES` の先頭に連結する。
- `tokens.ts` の `typography` を次にする。日本語など Latin 以外の文字は、表示する環境の `sans-serif` / `monospace` に任せる。

```ts
const typography = {
  sans: "'Riffra Inter', 'Riffra Music', sans-serif",
  mono: "'Riffra JetBrains Mono', 'Riffra Music', monospace",
};
```

- `tsconfig.json` の `compilerOptions.types` に `vite/client` を足し、`?url` の import を型検査できるようにする。
- Vite のライブラリビルドは `?url` の資産を base64 で JS に埋め込む。`npm run build` が出す実行ファイルは `dist/index.js` 1 つで完結し、ほかに出るのは `index.js.map` と型宣言だけになる。

### 4.2 `mount` の準備完了

`VisualTheme.mount` の戻り値を `Promise<void>` にする（`src/types.ts`）。

```ts
/**
 * Builds the theme inside `container`. The promise resolves once the fonts
 * are loaded and the timeline has been measured, so the next `render` draws
 * final pixels.
 */
mount(container: HTMLElement, snapshot: VisualSnapshot): Promise<void>;
```

`studio-console` の `mount` は DOM を同期的に組み立てたあと、次の 2 つがそろったら解決する。

1. `STUDIO_CONSOLE_FONT_LOADS` の各指定に対する `doc.fonts.load(font, text)`。そろったら `renderLastFrame()` を呼び、フォントの読み込み前に描いた Canvas の文字を描き直す。
2. `PianoRollView.measured`（新設、`readonly measured: Promise<void>`）。`ResizeObserver` の最初の通知で解決する。`ResizeObserver` が無い環境では、生成した時点で解決済みにする。

解決前に `unmount` された場合も Promise は解決し、描画はしない。Desktop の `ShowcaseStage` は `void theme.mount(...)` として結果を待たない。

### 4.3 `9:16` の構図

縦型動画は、配信アプリが画面の上端と下端に自分の表示を重ねる。`9:16` では 1080 × 1920 を基準に、上から 96px（ステータスバー）と下から 240px（再生の操作）を空け、その間を使い切る。

- テーマ全体を `zoom: 1.5` で描く。スマートフォンの画面で文字が読める大きさになる。
- 上に、調・五度圏・色の凡例を中央の 1 本の軸に縦に並べる（調が見出し、五度圏が主役、凡例が注記）。凡例は横並びの中央揃えで折り返す。その下にタイムラインを残りの高さいっぱいに広げる。
- 値（`zoom` した CSS px）: 五度圏 270px、調の主音 30px、凡例 13px、要素の間 10px、上の帯の余白 10px 24px 26px。
- `.sc-root` を `container-type: size` にし、本体を新しい要素 `.sc-frame` で包む（`.sc-root > .sc-frame > main`）。`.sc-root[data-layout="9:16"] .sc-frame` に `margin-top: 5cqh; margin-bottom: 12.5cqh;`（96 / 1920 と 240 / 1920）を与える。`zoom` した `.sc-root` の中で測るので、物理の寸法が保たれる。空けた領域はテーマの面の色のまま、何も描かない。
- タイムラインの Canvas は、実ピクセルの倍率を `devicePixelRatio × currentCSSZoom` にして、`zoom` しても鮮明に描く。
- `16:9` と `free` の配置は変えない。

### 4.4 外部から使う API

`dist/index.js` の公開 API はそのまま変えない。外部の動画ツールから使うのは次の 3 つである。

| 用途            | API                                                                                                                                 |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| Showcase を描く | `createStudioConsoleTheme()` の `mount(container, snapshot)`（準備完了を待つ）と `render(snapshot, timeSec, { colorMode, layout })` |
| 時刻で引く      | `findSectionAt`・`findChordIndexAt`・`findTempoAt`・`findFirstAtOrAfter`・`derivePulseLanes`                                        |
| 表示を整える    | `formatMusicSymbol`・`formatScaleLabel`                                                                                             |

テーマはヘッダー（曲名・セクション・BPM）を持たない。`onSeek` と `onColorModeChange` を渡さなければ、クリックシークも色分けの選択欄も出ない。`render` は `timeSec` だけで決まるので、時刻を指定して 1 フレームずつ撮るツールからも呼べる。

---

## 5. 同梱リソースの準備と配布

`apps/desktop/src-tauri/resources/showcase/` に次を置き、Tauri が `riffra-resources/showcase/` として配布する。

| ファイル                | 元                                                         |
| ----------------------- | ---------------------------------------------------------- |
| `visual-renderer.js`    | `packages/visual-renderer/dist/index.js`                   |
| `OFL-Inter.txt`         | `node_modules/@fontsource-variable/inter/LICENSE`          |
| `OFL-JetBrainsMono.txt` | `node_modules/@fontsource-variable/jetbrains-mono/LICENSE` |
| `OFL-NotoMusic.txt`     | `node_modules/@fontsource/noto-music/LICENSE`              |

| 箇所                                     | 内容                                                                                                                                                                                                                   |
| ---------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `scripts/dev/ensure-desktop.mjs`         | `function stageShowcaseResources()` を足す。`npm run build --workspace @riffra/visual-renderer` を実行し、上の 4 ファイルを `resources/showcase/` へ上書きコピーする。ビルドは数秒なので、変更の有無を判定せず毎回行う |
| `scripts/dev/ensure-desktop.mjs`         | `main()` の `stageRiffraMcp({ configuration: 'dev' })` の次で `stageShowcaseResources()` を呼ぶ。`build-desktop.mjs` はこの `main()` を実行するので、インストーラのビルドにも同じ準備が入る                            |
| `apps/desktop/src-tauri/tauri.conf.json` | `bundle.resources` に `"resources/showcase": "riffra-resources/showcase"` を足す                                                                                                                                       |

`apps/desktop/src-tauri/resources/` は Git 管理外なので、生成物はコミットしない。

---

## 6. Desktop

### 6.1 状態

`apps/desktop/src/session/slices/workspace.ts`:

```ts
export type ShowcaseFrame = 'free' | '16:9' | '9:16';
```

`initialPresentation()` に `showcaseFrame: 'free'` と `showcaseClean: false` を足す。既存の `viewMode` と同じく、Host の再接続・Project の切替・`workspace.reset()` では初期化しない。

| 操作                             | 内容                                                  |
| -------------------------------- | ----------------------------------------------------- |
| `setShowcaseFrame(frame)`        | 画面枠を変える                                        |
| `setShowcaseClean(clean)`        | クリーン表示を切り替える                              |
| `setViewMode` / `toggleViewMode` | `edit` へ移るときは `showcaseClean` も `false` にする |

クリーン表示が効いているかは、`selectShowcaseClean = (state) => state.workspace.viewMode === 'showcase' && state.workspace.showcaseClean`（`session/selectors.ts`）の 1 か所で判定する。

### 6.2 上部バー

Showcase では取り消し・やり直しを使わないので、その位置を Showcase の操作に置き換える。リグ・表示切替・Transport・オーディオの並びは変えない。

```text
Edit     : [Project ▾] [↶ ↷]             | [Rig] | [✎ ▣] [Transport] [Audio]
Showcase : [Project ▾] [Fit|16:9|9:16] [⛶] [⇪]  | [Rig] | [✎ ▣] [Transport] [Audio]
                       枠（切替）      クリーン 書き出し
```

新しいコンポーネント `apps/desktop/src/features/showcase/ShowcaseControls.tsx` を置く。`GlobalControlBar` は `viewMode === 'showcase'` のとき、`historyControls` の代わりにこれを出す。

| ボタン                                                        | `aria-label`            | `title`                                        | 動き                                                             |
| ------------------------------------------------------------- | ----------------------- | ---------------------------------------------- | ---------------------------------------------------------------- |
| 枠（3 つ、`role="group"` `aria-label="Frame"`、文字のボタン） | `Fit` / `16:9` / `9:16` | `Fit the window` / `16:9 frame` / `9:16 frame` | `setShowcaseFrame`。選んでいる枠が `aria-pressed` で面の色を持つ |
| クリーン表示                                                  | `Clean display`         | `Clean display (H)`                            | `setShowcaseClean(true)`                                         |
| 書き出し                                                      | `Export for Video`      | `Export for Video`                             | §6.5                                                             |

- 枠は選択の切替なので、共通の切替部品 `controls.segmented`（`shared/ui/controls.module.css`）で描く。上部バーでは、高さを隣のアイコンボタンと同じ `--size-control-dense` にし、3 つの幅を最も広いラベルにそろえる（`grid-auto-columns: 1fr`）。クリーン表示と書き出しは操作なので、既存の `historyControls` / `viewModeControls` と同じアイコンボタンにし、`GlobalControlBar.module.css` の同じ規則（`.showcaseControls > button`）で整える。形の違いで、選ぶものと押すものを見分けられる。
- `Icon.tsx` に `cleanDisplay`・`exportVideo` を足す。既存のアイコンと同じ 24 × 24 の塗りのパスで描く。
- 枠とクリーン表示は Host に依存しないので常に押せる。書き出しは、Host が使えないとき・Project の切替中・Background Job の実行中（`state.jobs.active` がある）に無効にする。

### 6.3 クリーン表示

画面収録のために、Showcase 以外をすべて隠す。

- `AppShell` は `selectShowcaseClean` が真のとき `GlobalControlBar` と `NoticeBar` を描かない。`.appShell` に `clean` クラスを付け、`grid-template-rows: minmax(0, 1fr)` と `grid-template-areas: 'body'` にする。`WorkspaceWait` と `ToastStack` は残す。
- 戻すのは、画面上の `Exit clean display` ボタン、`H`（§6.6）、`V` で Edit へ移ったとき（§6.1）。`Esc` は使わない。`Modal` の `Esc` 処理は開いたときに `window` へ登録されるため、アプリのショートカットより後に動く。`Esc` を使うと、Command Palette を閉じる操作でクリーン表示まで戻ってしまう。
- `Exit clean display` ボタン（`apps/desktop/src/features/showcase/CleanDisplayExit.tsx`）は、クリーン表示のあいだ `ShowcaseWorkspace` の区画の右上（`--space-3` の余白）に置く。アイコン `close` と文字 `Exit clean display` を持ち、`aria-label` は `Exit clean display`、`title` は `Exit clean display (H)`、押すと `setShowcaseClean(false)`。収録に映らないよう、区画の上でポインターが動いたときだけ現れ、最後の動きから 2000 ms後と、ポインターが区画を出たときに隠れる。
- Command Palette の `VIEW` に、Showcase のときだけ `Clean display`（説明 `Hide everything but the Showcase`、実行で `setShowcaseClean(true)`）を足す。

### 6.4 画面枠

`ShowcaseWorkspace` は `showcaseFrame` に応じてテーマを置く。

| 枠     | テーマの CSS 寸法 | 置き方                                                                                          |
| ------ | ----------------- | ----------------------------------------------------------------------------------------------- |
| `free` | 作業領域いっぱい  | 現状どおり                                                                                      |
| `16:9` | 1920 × 1080       | 作業領域に収まる最大の倍率 `min(幅 / 1920, 高さ / 1080)` で `transform: scale()` し、中央に置く |
| `9:16` | 1080 × 1920       | 同じく `min(幅 / 1080, 高さ / 1920)`                                                            |

- 1920 × 1080 / 1080 × 1920 でテーマを組み、縮小して見せる。外部で同じ寸法の動画を作れば、文字の大きさと配置の比率が一致する。
- 倍率は作業領域の `ResizeObserver` から求める。枠の外は `--color-bg-app`。
- テーマへ渡す `ViewState` は `layout: showcaseFrame`。色分けの選択欄（`onColorModeChange`）は、`showcaseFrame === 'free' && !clean` のときだけ渡す。動画の枠とクリーン表示は凡例だけを出すので、選択欄が収録に映らず、フォーカスを持ち続けることもない。
- クリックシークは変換後の矩形で位置を求めているので、縮小しても正しく働く。

### 6.5 `Export for Video`

新しいフック `apps/desktop/src/features/showcase/hooks/useVisualExport.ts` が、ボタンの処理を持つ。

1. `saveVisualExportFolder(defaultName)` で、作るフォルダのパスを受け取る。`apps/desktop/src/native/dialog.ts` に追加し、中身は `save({ defaultPath: defaultName, title: 'Export for Video' })`。`defaultName` は Project 名 + `-visual`、Project 名が無ければ `riffra-visual`。キャンセルなら何もしない。
2. `state.jobs.run(start, onCompleted, onFailed)` を呼ぶ。`start` は次を順に行う。
   1. `api.exportVisual(path)`
   2. `api.startRenderJob({ range: { kind: 'entireArrangement' }, trackId: null, normalize: false, outputPath: joinPath(exported.path, 'master.wav') })`
   - 進行中は既存の `BackgroundJobNotice` が `Rendering` と進み具合を出し、取り消しもそこから行える。
   - 1 が成功して 2 が失敗すると、WAV の無いフォルダが残る。失敗の通知で知らせ、フォルダは消さない。
3. 完了したら `notify.success('Exported for video', { message: path })`。
4. 失敗したら `notify.error('Could not export for video', { message })`。

| 箇所                                               | 内容                                                                                                                                    |
| -------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/desktop/src/native/api/project.ts`           | `exportVisual(path: string): Promise<VisualExport>`。`dispatchControl({ command: 'project.export-visual', params: { path } })`          |
| `apps/desktop/src/shared/path.ts`                  | `joinPath(directory: string, name: string): string`。`directory` に `\` が含まれれば `\`、無ければ `/` で区切る。末尾の区切りは重ねない |
| `apps/desktop/src/test/support/fake-native-api.ts` | `case 'exportVisual'` で `{ path }` を返す                                                                                              |

ブラウザープレビュー（`preview-api.ts`）は、`reads` に無いメソッドを自動で失敗させるので変更しない。

### 6.6 ショートカット

`apps/desktop/src/app/hooks/useAppShortcuts.ts` で、`V` と `H` を `onKey` の先頭（Host の準備と Workspace Wait の判定より前）で処理する。どちらも表示を変えるだけの操作で、ボタンと同じく Host の状態に左右されない。キーは `event.code`（`KeyV` / `KeyH`）で照合し、日本語 IME が有効で `event.key` が `Process` になっていても働く。条件は `!event.defaultPrevented`・修飾キーなし・`!event.repeat`・入力中でない。

| キー | 条件                      | 動き                       |
| ---- | ------------------------- | -------------------------- |
| `H`  | `viewMode === 'showcase'` | `showcaseClean` を反転する |

Showcase 中は PC キーボード演奏（`useLivePlay`）を持つ `EditorWorkspace` がアンマウントされているので、`H` が演奏キーとぶつかることはない。

---

## 7. エージェント向け文書

`agents/skills/riffra-headless/SKILL.md` の `project export-visual` の項を、次の内容に置き換える。

- `project export-visual <path>`: アクティブな Project の可視化データ（`visual.json`）と、それを描くレンダラー（`visual-renderer.js`）を新しいフォルダへ書き出す。フォルダは存在してはならない。時刻は曲頭からの秒で、テンポ・拍子・拍・区間と調・コード進行・トラック分類・実際に鳴るノート・ドラムレーンを含む。
- 完成 WAV は `render start --output-path <path>/master.wav` で同じフォルダへ書き出せる。データと音がずれないよう、2 つの間に Project を編集しない。
- 動画にするとき:
  - `visual-renderer.js` を ES モジュールとして import し、`createStudioConsoleTheme()` の `mount` が解決するのを待ってから、各フレームで `render(snapshot, t, { colorMode, layout })` を呼ぶ。描画は `t` だけで決まる。
  - Showcase と同じ見た目にするには、`16:9` は 1920 × 1080、`9:16` は 1080 × 1920 の要素に `mount` する。
  - 独自の映像を作るときは、`visual.json` の `beats`・`drumLanes` の打点・`sections` の境界・`chords` の区間・ノートの `lyric` を演出のきっかけに使える。時刻で引く関数（`findSectionAt` など）も同じモジュールから import できる。

---

## 8. 文書の反映

| 文書                                 | 反映する事実                                                                                                                               |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `docs/ui-design.md` §3.5             | Showcase の上部バーの操作（枠・クリーン表示・書き出し）、クリーン表示、画面枠                                                              |
| `docs/ui-design.md` ショートカット表 | `H`（Showcase のクリーン表示を切り替える）                                                                                                 |
| `README.md`                          | `riffra-resources` に Showcase のレンダラーが同梱されること。開発時の `RIFFRA_SHOWCASE_RESOURCES_ROOT`                                     |
| `design/visual-snapshot.md`          | `project export-visual` の params・書き出すもの・CLI の例                                                                                  |
| `design/showcase-ui.md` §5・§7       | 書き出しが `visual.json` とレンダラーのフォルダであること、WAV は `render start` で書くこと、Riffra は動画ツールの作品の構成を知らないこと |
| `design/showcase-renderer.md`        | §1.3 の範囲、§4.1 の構成（`fonts.ts`）、§4.2 の `mount` の戻り値、§5.1 の配置（`9:16` のセーフエリア）、フォント                           |

---

## 9. テスト観点

| 層         | 置き場所                                                        | 確かめること                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| ---------- | --------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Rust       | `crates/riffra-runtime/src/visual/mod.rs`                       | クリップのある Project で §3.1 のファイルが書かれ、`visual.json` が `snapshot_optional` と一致し、リソースのファイルがそのままコピーされること。既存のフォルダ・空の Project・リソースの欠落を、書き始める前に拒否して何も作らないこと                                                                                                                                                                                                                                                        |
| Rust       | `crates/riffra-runtime/src/dispatcher/project.rs`               | 既存の `project.export-visual` のテストを、フォルダの書き出しに置き換える                                                                                                                                                                                                                                                                                                                                                                                                                     |
| CLI        | `apps/cli/src/args.rs`                                          | `project export-visual <path>` が `ProjectExportVisualParams { path }` に変換されること                                                                                                                                                                                                                                                                                                                                                                                                       |
| CLI        | `apps/cli/src/resources.rs`                                     | `RIFFRA_SHOWCASE_RESOURCES_ROOT` の上書きと空文字の拒否、実行ファイルの隣の既定値                                                                                                                                                                                                                                                                                                                                                                                                             |
| レンダラー | `packages/visual-renderer/src/__tests__/studio-console.test.ts` | `mount` の Promise がフォントの読み込みと最初の計測の後で解決し、計測の前に `unmount` されても解決すること。Canvas の実ピクセルが `devicePixelRatio × currentCSSZoom` に従うこと。スタイルに 3 つの `@font-face` が入ること。jsdom には `document.fonts` が無いので、`load` を持つスタブを `document` に定義する                                                                                                                                                                              |
| Desktop    | `apps/desktop/src/test/features/showcase/`                      | Showcase で上部バーに枠・クリーン表示・書き出しが出て、履歴のボタンが消えること。クリーン表示で上部バーと NoticeBar が消え、ポインターを動かすと現れる `Exit clean display` ボタン・`event.code` の `H`（IME 中の `key: 'Process'` を含む）・`V` で戻ること。枠で `layout` が変わり、色分けの選択欄が `Fit` のクリーン表示でないときだけ出ること。書き出しが `exportVisual` の後に `master.wav` への `startRenderJob` を呼ぶこと。テーマを mount するので `document.fonts` のスタブを定義する |
| Desktop    | `apps/desktop/src/test/shared/`                                 | `joinPath` が `\` と `/` の区切りを保ち、末尾の区切りを重ねないこと                                                                                                                                                                                                                                                                                                                                                                                                                           |

---

## 10. 検証

### 10.1 コマンド

- Rust:
  - `cargo fmt --manifest-path Cargo.toml --all --check`
  - `cargo clippy --manifest-path Cargo.toml --workspace --all-targets -- -D warnings`
  - `cargo test --manifest-path Cargo.toml --workspace`
- 型生成: `npm run gen:types`
- TypeScript:
  - `npm run typecheck`
  - `npm run test`
  - `npm run build --workspace @riffra/visual-renderer`
  - `npm run lint`
  - `npm run knip`
  - `npx prettier --check <changed files>`

### 10.2 実データでの確認

見た目は部品単体ではなく、Desktop の全体 CSS を読み込んだ実アプリと実際の曲で確かめる。

1. Desktop で実際の曲を開き、Showcase の `Fit` / `16:9` / `9:16` とクリーン表示のスクリーンショットを撮る。`9:16` の上の余白と構図（上に調・五度圏・凡例の縦軸、下 240px の空き）、上部バーを狭めたときの重なりが無いことと、フォント（`♭` `♯` を含むコード名）を確かめる。
2. 同じ曲を `Export for Video` で書き出し、`visual.json`・`visual-renderer.js`・`OFL-*.txt`・`master.wav` がそろうことを確かめる。
3. リポジトリの外の作業用ディレクトリで、書き出したフォルダを使う最小の動画を外部の動画ツール（HyperFrames）で作る。`16:9` と `9:16` の両方で、コードの変わり目を含む 3 つの時刻のフレームが、1 の同じ時刻のスクリーンショットと同じ配置・同じ字形であることを確かめる。この動画のファイルはリポジトリに入れない。
