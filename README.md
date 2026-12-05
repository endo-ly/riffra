# Riffra

**AIと人間が同じセッションで曲を作る**DAW。楽器や声の録音から素材を育て、時間軸上で音楽として組み立てる。楽曲・素材・制作の文脈はすべて手元のディスクに留まり、クラウドには出ない。

実現しているのは、制作の操作と状態をGUIの奥に閉じない設計である。正準状態・命令契約・イベント同期を外部に開き、Desktop GUIとCLIが同一の正準状態を共有する。GUIで作りかけた曲をエージェントがCLI経由で組み続き、逆にCLIで組んだ楽曲をGUIで開いて仕上げる、といった分担がそのまま動く。ヘッドレスでの楽曲制作・再生・レンダリングまで可能。

- **AIと共同できるセッション** — 正準状態と命令契約を共有するGUIとCLI。エージェントはヘッドレスでセッションを編集・再生・レンダリングできる
- **文脈が失われない素材** — 録音は機器・ラック・録音条件・由来とセットで残る。「あの音、どう作ったっけ」を人間に残すと同時に、AIが素材を理解して作業するための機械可読な文脈になる
- **手元で完結するデータ** — セッション・素材・ライブラリはすべてローカルディスクに保存され、ネットワーク非依存。AIが作品に触れても中身は外に出ない

詳細な製品構想は [docs/CONCEPT.md](docs/CONCEPT.md) を参照。

## 全体像

```text
┌───────────────────────────────────────────────┐
│  Desktop Tauri シェル（1プロセス）              │
│  React フロントエンド ── Tauri IPC ── Rust      │
│  HostConnectionManager ── Embedded / Attached   │
└──────┬──────────────────────┬─────────────────┘
       │ JSON Lines (stdin/stdout)
┌──────▼──────────┐   ┌───────▼─────────┐  ┌─────────────────┐
│ riffra-audio    │   │ riffra-plugin-  │  │ riffra-render   │
│ リアルタイム音声 │   │ scan            │  │ オフライン      │
│ (C++ / JUCE)    │   │ VST3 スキャン    │  │ レンダリング    │
└─────────────────┘   └─────────────────┘  └─────────────────┘
```

GUIを使わない場合は `riffra serve` が `riffra-runtime::DawHost` を起動する。
DesktopとHeadless Hostは同じ正準状態・投影・ローカル制御契約を共有し、起動中のHostは
`<data_root>/control/host.json` に接続情報を公開し、current-user Local Host Registryへ
instanceごとのentryを登録する。
DesktopはHostConnectionManagerを介して自身のEmbedded Hostまたは別プロセスのAttached Hostへ接続する。

- リアルタイム音声は常に **riffra-audio サイドカー**（C++ / JUCE）が担当し、Tauri プロセスは音声コールバックやプラグインコードを実行しない
- セッション・素材・由来の正準状態は **riffra-core**（Rust）が保持し、WebView と サイドカーは契約された型と命令のみで接続される
- データはすべてローカルディスクに保存される（ネットワーク非依存）

## リポジトリ構成

| パス                         | 内容                                                                             |
| ---------------------------- | -------------------------------------------------------------------------------- |
| `apps/desktop/`              | Tauri デスクトップアプリ（React フロントエンド + `src-tauri` Rust バックエンド） |
| `apps/cli/`                  | Standalone編集、`riffra serve`、Hostへの`--attach`を提供するCLI                  |
| `apps/mcp/`                  | 稼働中のHostをMCP(stdio)から操作するサーバー                                     |
| `crates/riffra-core/`        | Application / Domain / Ports（Session / Asset / Rack / 履歴）                    |
| `crates/riffra-control/`     | Local Host間通信の契約（endpoint / registry / transport / client）               |
| `crates/riffra-host/`        | 版の履歴・作業状態の保存、Asset、Project、制作ファイル解析、DataRoot所有         |
| `crates/riffra-runtime/`     | Desktop と Headless Host が共有するRuntime型・投影・ローカル制御の基盤           |
| `native/audio-engine/`       | リアルタイム音声エンジンのサイドカー（C++ / JUCE）                               |
| `packages/visual-renderer/`  | `VisualSnapshot` の時刻クエリと描画テーマを提供する独立パッケージ                |
| `contracts/execution-graph/` | Rust が生成し C++ が検証する実行グラフ契約フィクスチャ                           |
| `scripts/`                   | 型生成（`gen-barrel.js`）などの開発スクリプト                                    |
| `docs/`                      | 設計・調整ドキュメント                                                           |
| `agents/skills/`             | AI エージェントが参照するスキル（CLI ヘッドレス操作）                            |

依存関係は npm workspace（`@riffra/desktop` / `@riffra/visual-renderer`）と Cargo workspace（`riffra-core` / `riffra-control` / `riffra-host` / `riffra-runtime` / `riffra-cli` / `riffra-mcp` / デスクトップバイナリ）で管理する。

## 技術スタック

| 層               | 技術                                                                  |
| ---------------- | --------------------------------------------------------------------- |
| シェル           | Tauri 2                                                               |
| フロントエンド   | React 19 + TypeScript + Vite                                          |
| バックエンド     | Rust（edition 2024）                                                  |
| リアルタイム音声 | C++ / JUCE サイドカー                                                 |
| 永続化           | SQLite（ライブラリ索引）、JSON（版の履歴と作業状態）、WAV（録音素材） |

## 開発

### 前提条件

- Node.js と npm
- Rust toolchain（`Cargo.toml` の `rust-version` を確認）
- ネイティブ音声エンジンをビルドできるCMakeと対応するC++ toolchain（`native/audio-engine/` 参照）
- アップデータ用の署名鍵ペア `.tauri/riffra-updater.key`（Git管理外。`npm run build:tauri` / `npm run release:tauri` に必須）。配布済みアプリの更新検証はこの鍵ペアの公開鍵に固定されるため、紛失時はバックアップから復元する。新しい鍵の生成は初回セットアップ時のみ行う
- CLIまたはHeadless Hostを起動するには、同梱Built-in instrument resourceが必要。`./native/audio-engine/build.sh Debug` またはWindowsの `./native/audio-engine/build.ps1 -Configuration Debug` がサイドカーとresourceを配置する。別の場所へstagingしたresourceを使う場合は `RIFFRA_BUILTIN_INSTRUMENTS_ROOT` に `instruments/builtin` のパスを指定する
- `project export-visual` には、Showcaseのレンダラーとフォントのライセンスを置いた `riffra-resources/showcase` が必要。インストール済みデスクトップには同梱される。リポジトリから動かすときは `npm run ensure:desktop-runtime` が `apps/desktop/src-tauri/resources/showcase` に用意するので、`RIFFRA_SHOWCASE_RESOURCES_ROOT` にそのパスを指定する

Linux ではトラックワーカーをリアルタイム優先度で起動できる `RLIMIT_RTPRIO`（99）の設定が必要である。音声サイドカーとオフラインレンダラーはこの権限を持つプロセスから起動する。

### コマンド

```powershell
npm install            # npm workspace の依存関係を導入
npm run dev            # Vite のみでフロントエンド開発（ブラウザ）
npm run dev:tauri      # 起動前に不足・古いruntimeだけを準備してTauriを起動
npm run build:tauri    # サイドカー・リソース・署名鍵を準備してNSISインストーラと更新成果物をビルド
npm run release:tauri  # バージョン（v年.月.日）を印字してビルドし、GitHub Releaseとして公開
npm run ensure:desktop-runtime # Desktop用sidecarとresourceの状態を確認・準備
npm run test            # フロントエンドの全テスト

npm run gen:types      # Rust 定義から TS 型を再生成（ts-rs + gen-barrel.js）
npm run check          # 型チェック + ビルド + テスト

npm run lint           # ESLint + Stylelint
npm run lint:css       # Stylelint（z-index は tokens.css のレイヤートークンを使用）
npm run typecheck      # tsc

cargo run -p riffra-cli -- --data-root ./riffra-data session get
cargo run -p riffra-cli -- --data-root ./riffra-data --interactive
cargo run -p riffra-cli -- --data-root ./riffra-data serve --safe-mode
cargo run -p riffra-cli -- --attach session get
cargo run -p riffra-mcp -- --host <instance-id>

# Native audio engineを使うLive Host
./native/audio-engine/build.sh Debug
cargo run -p riffra-cli -- --data-root ./riffra-data serve
```

`serve` はフォアグラウンドでHostを保持し、起動診断を標準エラーへ出力する。
`--attach` は既存Hostへ接続し、DataRootを直接開かない。
インストール済みデスクトップでは、CLIが実行ファイルと同じディレクトリ(既定 `%LOCALAPPDATA%\Riffra`)へ `riffra.exe` として同梱され、アプリの更新に合わせて更新される。
ヘッドレス操作のコマンドカタログと運用手順は `agents/skills/riffra-headless/` を参照。
MCPサーバーの起動、クライアント設定、ツールの呼び方は [docs/mcp.md](docs/mcp.md) を参照。

## ドキュメント

| ドキュメント                                   | 内容                                                                       |
| ---------------------------------------------- | -------------------------------------------------------------------------- |
| [docs/CONCEPT.md](docs/CONCEPT.md)             | 製品構想（価値、二つの制作領域、利用の形）                                 |
| [docs/architecture.md](docs/architecture.md)   | システム構造と共通の仕組み（原則、プロセス、状態モデル、コミット、永続化） |
| [docs/audio-engine.md](docs/audio-engine.md)   | 音声実行の設計（投影、経路、録音、音源とプラグイン、安全機構）             |
| [docs/data-model.md](docs/data-model.md)       | 正準モデルのカタログと規則                                                 |
| [docs/ipc.md](docs/ipc.md)                     | IPC 境界の契約（Tauri 命令 / イベント / サイドカープロトコル）             |
| [docs/mcp.md](docs/mcp.md)                     | MCPサーバーの接続、ツール呼び出し、応答、配布                              |
| [docs/ui-design.md](docs/ui-design.md)         | UI設計（画面の骨格、各領域の操作、ショートカット）                         |
| [docs/score-yaml.md](docs/score-yaml.md)       | Score YAMLの読み込み、演奏内容の対応、音源の保存                           |
| [docs/test-strategy.md](docs/test-strategy.md) | テスト戦略                                                                 |
