## はじめに

- **本来の目的を見失わない**こと。特に失敗が続くと、目の前の問題解消に目的が移りがち。本来の目的が最も大事である。「木を見て森を見ず」「手段と目的の混同」を禁ずる。
- 指摘に対する過剰最適化はNG。言われた指摘を呪文に様に唱え、それだけに視線が向くことを禁ずる。

## Project

- **概要**: AI と人間が同一セッション・正準状態・履歴を共有するローカル完結型の AI ファースト DAW（Desktop GUI / `riffra` CLI / `riffra mcp` が共通 Host を操作）。Desktop は常駐 `riffra serve` Host に Attach し、自身は接続クライアントとして動作する
- **Score YAML**: 相対度数・音楽座標で記述する宣言的楽譜言語で、厳格な検証と DAW プロジェクトとの双方向同期に対応
- **制作・音声基盤**: 専用音声エンジン（C++/JUCE）、60 種の内蔵音源・16 種の内蔵エフェクト・VST3、Group/Return/Sidechain、非破壊 Raw+Processed 録音・Rig を備える
- **Visual 拡張**: Showcase モード（`Fit`/`16:9`/`9:16`）と `VisualSnapshot`/`VisualTheme` 契約による拡張、`visual.json`＋`master.wav` の映像向け書き出しに対応

### リポジトリの地図

- `apps/` — `desktop`（PC 用画面 `app`・スマホ用画面 `mobile`・ブラウザの入り口 `web` を持つ React UI と Tauri シェル）、`cli`（Standalone / `serve` / `mcp` / `web` / `--attach`）
- `crates/` — Rust Host 群。`riffra-core`（ドメイン・正準状態）、`riffra-host`（永続化・素材）、`riffra-api` / `riffra-control`（命令契約・接続）、`riffra-catalog`（音源・プラグイン）、`riffra-score`（楽譜言語）、`riffra-engine`（実行・音声監督）、`riffra-runtime`（合成ルート）
- `riffra-runtime/src/` — `host` が合成とライフサイクル、`dispatcher` / `session` が編集実行、`render` / `recording` / `jobs` / `analysis` が制作処理、`control` / `events` / `protocol` が Host 境界
- `packages/visual-renderer/` — Showcase と動画書き出しで共有する描画クエリ・テーマ
- `native/audio-engine/` — 実時間音声・オフラインレンダー・VST3 スキャンを担う C++/JUCE 実装
- `contracts/` — Rust・TypeScript・C++ 間の IPC・実行グラフ・スキーマ契約とコード生成
- `scripts/` — `lib/`（共通実行）、`gen/`（型・契約生成）、`verify/`（検証）、`dev/`・`release/`（開発・リリース補助）
- `docs/` — 確定した全体仕様（`architecture.md` 起点）。`design/` — 領域別の設計メモ
- Rust のクレート層は `riffra-core` / `riffra-control` を最下層とし、`riffra-runtime` が composition root。許可依存の正本は `scripts/verify/crate-deps.mjs`
- フロントエンドは `app` → `features` → `session` → `native` → `model` の片方向依存とし、ブラウザの入り口 `web` は `app`・`mobile`・`session`・`native`・`shared`・`styles` にだけ依存する（`features` と `model` は直接参照しない）。`app` と `mobile` は互いに参照せず、それぞれ `features`・`session` 以下・`shared`・`styles` に依存する（`mobile` が `features` から使えるのは `showcase`、`timeline/content`、`timeline/model`、`timeline/hooks/useWaveformAnalyses` に限る）。`features` 以下から `web`・`app`・`mobile` は参照できない。`shared` は `model`・`styles` のみ、`model` は葉に依存し、`styles` は `model`・`session` から参照できない。`session` の内部実装は `@/session` 経由でのみ参照し、`features` 同士の直接依存も禁止する。層制約は `eslint.config.js` の `no-restricted-imports` で強制し、CI の `npm run verify:fast` / `npm run verify:node` で検証する
- C++ 音声エンジンは 5 層（L0 `contract`・`concurrency`・`automation`、L1 `protocol`・`recording`、L2 `effects`・`plugins`・`instruments`・`rig`・`preview`、L3 `timeline`・`pipeline`・`render`・`device`、L4 `app`）の自層以下へのみ `#include` できる。層制約は `scripts/verify/cpp-deps.mjs` で強制し、CI の `npm run verify:fast` / `npm run verify:cpp` で検証する
- 詳細は `docs/architecture.md`を参照する

### 開発・検証コマンド

変更を仕上げる際は領域別の `npm run verify:*` を実行し、最後に `npm run verify` で全領域を通す。作業中の反復では対象ファイル・対象 crate に絞った個別コマンドを使う。

- 検証（仕上げ）
  - `npm run verify:fast`（format:check / lint / knip / typecheck / cargo fmt / crate 依存 / cargo machete）
  - `npm run verify:node`（format:check / lint / knip / typecheck / test / build。build を省く場合は `-- --no-build`）
  - `npm run verify:rust`（cargo fmt / crate 依存 / cargo machete / `riffra-desktop` を除く workspace の clippy・test）
  - `npm run verify:tauri`（Tauri の clippy・test / 生成型の整合確認）
  - `npm run verify:contracts`（契約スキーマ / C++ コーデックの整合確認）
  - `npm run verify:cpp`（clang-format 確認 + C++ ビルド + CTest）
  - `npm run verify:cpp -- --format-only`（clang-format のみ・全ファイル）
  - `npm run verify:cpp -- --format-only --base <sha>`（clang-format のみ・PR 差分）
  - `npm run verify`（contracts → rust → tauri → node。C++ は `verify:cpp` で個別に実行する）
- 生成
  - `npm run gen:types`（Rust 定義から TypeScript 型と両パッケージの barrel を生成。フィクスチャ更新は `RIFFRA_UPDATE_CONTRACT_FIXTURES=1`、内蔵エフェクトカタログ更新は `RIFFRA_UPDATE_INTERNAL_EFFECT_CATALOG=1` を指定して実行）
  - `npm run gen:contracts`（Rust 契約型からスキーマと C++ コーデックを生成）
- Desktop / Runtime
  - `npm run dev:tauri`（不足・古いruntimeを準備してTauriを起動）
  - `npm run ensure:desktop-runtime`（Desktop用sidecarとresourceを準備）
  - `npm run build:web --workspace @riffra/desktop`（`riffra web` が配る静的ファイルを `apps/desktop/build/web` に作る）
- CLI / MCP
  - `cargo run -p riffra-cli -- --data-root ./riffra-data serve`
  - `cargo run -p riffra-cli -- mcp --host <instance-id>`
  - `cargo run -p riffra-cli -- web --origin <URL> --allow-user <LOGIN>`
  - リポジトリからCLI・Headless Hostを起動する場合、resourceには `RIFFRA_BUILTIN_INSTRUMENTS_ROOT` / `RIFFRA_SHOWCASE_RESOURCES_ROOT` / `RIFFRA_WEB_ROOT` を指定する
- 作業中の高速反復
  - TypeScript / Frontend: 個別テスト `npm run test -- src/<test-file>`（パスは`apps/desktop`基準）、`npm run typecheck --workspace @riffra/desktop`、`npm run build --workspace @riffra/desktop`、`npx eslint <changed TypeScript files>`、`npx prettier --check <changed TypeScript, CSS, JSON, or Markdown files>`
  - Rust: `cargo fmt --manifest-path Cargo.toml --all --check`、`cargo clippy --manifest-path Cargo.toml -p <crate> --all-targets -- -D warnings`、`cargo test --manifest-path Cargo.toml -p <crate>`
  - C++ / Native audio engine: CMake の configure・build・CTest・sidecar の install をまとめて実行する場合は Windows `.\native\audio-engine\build.ps1 -Configuration Debug` / macOS・Linux `./native/audio-engine/build.sh Debug`。個別には `cmake -S native/audio-engine -B native/audio-engine/build`、`cmake --build native/audio-engine/build --config Debug --parallel`、`ctest --test-dir native/audio-engine/build -C Debug --output-on-failure`、`clang-format --style=file -i <changed C++ files>`

### Rust /C++ の境界ルール

Rust owns canonical state.
C++ owns prepared realtime state.

Rust decides what the project means.
C++ decides how that state is executed as audio.

Persisted state belongs to Rust.
Ephemeral realtime state belongs to C++.

Editing creates changes in Rust.
C++ never independently edits the Project.

Rust sends immutable/versioned execution projections to C++.
C++ may reject a projection that cannot be executed safely, but does not redefine the domain rules.

Native interactions may originate state changes in C++ (e.g. VST editor),
but those changes must flow back to Rust if they are to become part of the Project.

### CSSデザイントークン

- 共通の背景・文字・境界線・アクセント・状態色は、`apps/desktop/src/styles/tokens.css` のRootトークンを正本とし、共通UIから直接参照する。機能別の中継・再定義は作らない。
- 機能固有の色や配色レシピだけを機能別トークンにする。Rootと同じ・近似色や透明度違いの重複定義は作らず、必要なら`color-mix()`を使う。
- 追加・変更時は参照箇所を確認し、未使用・未定義のデザイントークンを残さない。不要になった定義は同じ変更で削除する。

## 規約

### コーディング

- **「長期的な保守性」「コードの美しさ」「堅牢性」** を担保する
  - SOLID、KISS、YAGNI、DRY
  - 責務の分離: ビジネスロジック、UI、データアクセスなどを適切に分離
  - 可読性と美しさ: 意味のまとまりごとに構造化、重複排除 など
- **局所最適・過剰設計はNG**。シンプルさと全体最適を意識する。不必要なフォールバック、念のためだけで意味のない保守的なコードなどは不要。
- 場当たり的な対応は禁止（バグフォールバック、ビルド/テスト通過のためだけの本質的でない修正）。目の前の問題を解決できても負債を残したら意味がないどころかマイナス。
- 「後方互換」は負債。既存利用維持のための互換分岐や旧仕様フォールバックは追加しない。新仕様へ一直線に置き換える。例として、「機能を消したこと」に対するテストは絶対に不要。
- ゴミコードの完全排除: デッドコード（関数、変数、型）、本質的な意味を持たないテストは絶対に排除する。`#[allow(dead_code)]`などで隠すことは最も最悪。LINTで出ないゴミコード（テストからしか呼ばれていないものなど）も排除。LINTワーニングを隠すためだけの`#[cfg(test)]`は悪。
- 公開範囲は最小化する。新規APIは`private`から始め、必要に応じて `pub(crate)` / `pub(super)` を選択する。
- Test:
  - AAA パターンで読みやすく
  - テスト観点は最小に。重複した観点を無駄に増やさない。追加する場合は既存ケースの追加でできないか確認する
    - 無能なAI Agentはとにかくゴミみたいな意味のないテストケースを量産してそれだけで満足する。テストは追加だけでなく、既存で満たせないか、既存に統合できないかを考える。テスト削除の判断基準は「このテストを削除した場合、どのような現実的な不具合を見逃すのか」
  - Rustのunit testは対象実装と同じsource file内に置き、別moduleやtest fileへ集約しない
- その他ルール
  - コードコメント: 基本書かなくてよい。核としても、そのプログラム言語で一般的に書くとよいとされるコメントのみ
  - Logging: `tracing` を使用、機密情報禁止
  - Error: `thiserror` で構造化、`Display` は lower-case
  - Doc: public item に doc comment、`# Errors` / `# Panics` / `# Safety`
  - Commit: Conventional Commits
  - PR: ドラフトにしない
  - 現状の変更差分を確認せずにgit checkoutで履歴を戻すことは禁止。ユーザーが意図的に残している差分がある可能性があるため。

#### 壊れない構造にするために

1. 単一正本と完全網羅（SSOT & Exhaustiveness）
   - 同じ意味の状態を2つのフィールドや2つの層へ二重保持しない。派生状態は常に正本から導出する。
   - 境界DTO・IPC型は100%生成（`ts-rs` / `contracts`）で統一し、手書き定義の混在を禁止する。
   - `enum` の分岐に安易な `_ =>` を使わない。バリアント追加時にコンパイルエラーで漏れを検知させるため、共通アクセサ（`id()` / `state()` 等）を正本型側に集約する。

2. 誤用不能な API（Make Illegal States Unrepresentable）
   - 「ロック保持必須」「tick 0 基準」「解放前に使う」などの前提をコメントや規約に頼らず、型と引数（`&mut ProjectWriter`, `std::shared_ptr`, `(start_tick, end_tick)` 対など）で強制する。
   - 安全な新APIを導入したら、危険な旧API（生ポインタ返却など）は同じ変更で必ず削除する。並存は禁止。

3. 資源管理と終了順序の対称性（RAII & Reverse Teardown）
   - 子プロセス・一時ファイル・イベント購読・ロックは必ず RAII / Drop ガードで管理し、途中の早期 return（`?`）でリークさせない。
   - 終了処理は必ず「新規受付停止 → 上位ワーカー停止・状態フラッシュ → 下位リソース（サイドカー・デバイス・排他リース）解放」の順を守り、下位を止めた後に上位がアクセスする順序を禁止する。

4. 並行・ロック・RT 境界の制約
   - 排他ロック保持中、および非同期ランタイムのワーカースレッド上で、ブロッキング I/O・同期 IPC・無期限待機を行わない。
   - `Condvar` の通知は、待機条件となる全状態を保護する同一 `Mutex` のロック内で状態更新と対にして行う。
   - C++ オーディオ RT スレッドでは、ブロッキングロック取得・動的確保・ホスト通知（`setValueNotifyingHost` 等）を禁止する。制御スレッドとの同期は `try_to_lock` または不変スナップショット交換で行う。

5. 非同期・イベントの世代検証（Stale-Safe Async）
   - ロック外 I/O・非同期読込・キャンセル可能処理は、必ず世代番号（`epoch` / `serial`）または共通プリミティブ（`useSessionRead` 等）で検証し、古い完了やキャンセル後の応答で現在状態・再生・UI を上書きしない。

6. 失敗の明示（No Silent Swallowing）
   - `.ok()?`、`.catch(() => undefined)`、エラー時の `false` / `None` 変換で失敗を「正常な空状態」に化けさせない。失敗は構造化エラーで伝播・記録し、ユーザーキャンセルとは明確に区別する。

### ドキュメント

- 文書を書く際は、視野を広く、大局観を意識。あとから見て違和感なく読めるように。
- 文書作成時はどんな時でも **MECE** を意識する（セクション構成、要件定義、設計書、PR詳細などすべて）
- 実装後、関連内容が `docs/` にある場合は反映する。ただし「差分」を書くのではない。反映するのは明確な記載誤りの修正か、本当に記載するべき内容のみである。
- **メタ記述は一切書かない(重要)**: ユーザーに指摘された修正理由、単なる差分、過去の状態、進行管理上の名称(P0、P1、phase2、MVPなど)などは絶対に残してはならない。残すのは永続化すべき事実だけであり、。コード、コードコメント、コミットメッセージも同じ。絶対に書いてはならない。
- ドキュメントには「勾配」を付けることを意識する。勾配の無いドキュメントはただのデータである。記載する前に、まず文章の流れや章建て等の全体を確認する。決して直近だけ見て差分を挿入するというやり方にしてはならない。

### Review

- 「自己レビュー」とはなにか:
  - **目的**: 自分が持つコンテキストを活かし、他者レビューの前に、敵対的視点でレビューし実装不正をすべて潰すこと。実装者だからこそ効率よく発見できる類の欠陥（意図からの乖離・可視性の過剰・デッドコード・テストの assert 実効性・docs 整合）を、自分の手で撲滅する。
  - 証跡（チェックリスト・行番号・検証コマンドなど）は目的を達成する手段であり、リストを埋めることが完了ではない。
  - 本物のレビューなら、コンテキストを持つ者が実装を見直せばほぼ必ず何か見つかる。「何も見つからなかった」場合は未レビュー扱いと考える。

## さいごに

- 短期的視点での解決より長期的視点での解決
- 迷ったら一歩下がって俯瞰的・メタ的に思考する
