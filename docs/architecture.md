# Riffra アーキテクチャ

Riffra の全体構造、3 言語の責務分担、プロセス構成、ワークスペースと依存関係、および状態・編集・永続化を貫く共通の仕組みを定める。関連する設計は [data-model.md](data-model.md)(正準モデル)、[ipc.md](ipc.md)(境界契約)、[audio-engine.md](audio-engine.md)(音声実行)、[ui-ux.md](ui-ux.md)(UI/UX 仕様)を参照。

## 目次

- [1. 設計原則と 3 言語の役割](#1-設計原則と-3-言語の役割)
- [2. プロセス構成と実行モード](#2-プロセス構成と実行モード)
- [3. ワークスペース構成と依存方向](#3-ワークスペース構成と依存方向)
- [4. 状態の階層](#4-状態の階層)
- [5. 編集のライフサイクル](#5-編集のライフサイクル)
- [6. 永続化と回復](#6-永続化と回復)
- [7. 横断機構](#7-横断機構)

---

## 1. 設計原則と 3 言語の役割

Riffra は TypeScript・Rust・C++ の 3 言語で構成し、UI の応答性・状態の堅牢性・実時間音声処理の安全性をそれぞれの得意領域へ分離する。

| 言語       | 担当領域                                          | 役割                                                                                      |
| ---------- | ------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| TypeScript | PC・スマホ用 UI・可視化レンダラー                 | 正準状態の写しを描画し、利用者の操作を命令へ変換する。音声処理や永続化は直接扱わない      |
| Rust       | Host・ドメイン・Score・CLI・MCP・Web ゲートウェイ | 正準状態の所有、検証・正準化、永続化、履歴管理、実行グラフの投影、子プロセス監督を担う    |
| C++        | 音声エンジン・レンダラー・スキャナ                | 実時間音声コールバック、VST3 ホスティング、録音、オフライン書き出しを投影に従って実行する |

この分離の上で、システム全体は次の 5 つの原則で統一する。

| 原則                       | 意味                                                                                                                   |
| -------------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| 単一正本と一方向の投影     | 正準状態は Rust だけが所有し、TypeScript と C++ はその投影を受け取る。C++ 側で起きた変更も正準コミットを経て状態になる |
| クライアント共通の命令契約 | Desktop GUI・ブラウザ・CLI・MCP はすべて同一の Control Command を同じ Host へ送り、同じ正準状態と履歴を共有する        |
| プロセス分離による障害隔離 | 実時間音声とサードパーティ VST3 を別プロセスへ隔離し、プラグインの異常や再構築から制作状態と再生を守る                 |
| 厳格な境界と保存先行       | 境界データは型生成と契約フィクスチャで検証し、ディスクへの永続化が成功した後でのみ正準状態を進める                     |
| ローカル完結               | セッション・素材・ライブラリ・履歴はすべて手元のディスクに置き、ネットワーク接続なしで制作を完結させる                 |

---

## 2. プロセス構成と実行モード

### 2.1 プロセス構成

Riffra は制作状態を所有する Host を中心に、操作の入り口となるクライアント群と、音声・書き出し・スキャンを担うネイティブ子プロセスで構成する。

```mermaid
flowchart TB
    subgraph DESKTOP["Desktop 本体"]
        WEB["WebView (React)"] <-->|"Tauri IPC"| SHELL["Tauri シェル (Rust)"]
        TRAY["トレイアイコン"]
        SHELL -.-> TRAY
    end
    SHELL -->|"起動・PID 監視、Attached"| SERVE["riffra serve / Host (riffra)"]
    SHELL -->|"起動・stdin で停止"| WEBGW["riffra web"]
    SHELL -->|"公開設定の追加と削除"| TS["Tailscale Serve :8447"]
    BROWSER["ブラウザ (PC・スマホ)"] <-->|"HTTPS / WSS"| TS
    TS <-->|"HTTP / WS"| WEBGW
    WEBGW -->|"Attached"| SERVE
    CLI["riffra CLI"] -->|"Attached"| SERVE
    CLI -->|"起動・停止"| WEBGW
    MCP["riffra mcp (stdio)"] -->|"Attached"| SERVE
    SERVE -->|"JSON Lines"| ENGINE["riffra-engine --serve (C++/JUCE)"]
    SERVE -->|"1要求1プロセス"| ONESHOT["riffra-engine (--render / --probe / --scan)"]
```

| プロセス                    | 役割                                                                                              | 状態の持ち方                                                                                   |
| --------------------------- | ------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| Desktop 本体 (Tauri シェル) | ウィンドウとトレイ、Host 接続、ブラウザ公開と `riffra web` の管理、イベントの橋渡し               | 接続状態、ウィンドウ、トレイ、ブラウザ公開状態、ダイアログ                                     |
| Host (`riffra serve`)       | 正準状態・履歴・保存・投影・ジョブの監督                                                          | DataRootLease、AppCore、Runtime 状態                                                           |
| `riffra-engine`             | リアルタイム音声、オフラインレンダリング、プローブ、VST3 の列挙と検証                             | `--serve` は投影された準備済み実行状態のみを保持し、単発モードは要求ごとに完了とともに終了する |
| `riffra` (CLI)              | Standalone 編集、`serve`、Attached 接続                                                           | Standalone 時のみ DataRootLease と Core を保持                                                 |
| `riffra mcp`                | stdio 経由で稼働中 Host を操作する MCP サーバー                                                   | 接続先 Host へのクライアント状態のみ                                                           |
| `riffra web`                | 稼働中 Host を HTTP / WebSocket でブラウザへ公開する。Desktop が起動したものは stdin で寿命を結ぶ | 接続先 Host へのクライアント状態のみ(制作状態を持たない)                                       |

#### 起動と終了

| プロセス                      | 起動する側   | 終了のきっかけ                                                         | 起動元が異常終了したとき                                                   |
| ----------------------------- | ------------ | ---------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| Desktop 本体 (Tauri シェル)   | 利用者       | 公開していないときにウィンドウを閉じる、トレイの終了操作、アップデート | —                                                                          |
| Host (Desktop が起動)         | Desktop 本体 | Desktop 本体の終了時                                                   | `--managed-by-client-pid` の PID 消滅を検知し、保存して終了                |
| Host (外部で起動)             | CLI          | `host.shutdown` か終了シグナル                                         | 影響なし                                                                   |
| `riffra web` (Desktop が起動) | Desktop 本体 | 公開の停止、または Desktop 本体の終了時                                | stdin の切断で `Ctrl+C` と同じ手順により終了                               |
| `riffra web` (CLI が起動)     | CLI          | `Ctrl+C`                                                               | —                                                                          |
| ネイティブ子プロセス          | Host         | Host の終了時、単発は処理の完了時                                      | Windows は Job Object、他の OS は stdin 切断と `--parent-pid` の監視で終了 |

- Desktop 本体はユーザーごとに 1 つ。2 回目の起動は既存のウィンドウを前面に出すか、ウィンドウがなければ作り直す。
- ブラウザ公開中にウィンドウを閉じると、Desktop 本体はトレイに残り、Host と `riffra web` は動き続ける。
- 録音・書き出しを中断する終了は、実行する前に確認する。
- 起動・停止・失敗の記録先は `<data_root>/logs/` の `desktop.log` と `host.log`。
- `riffra web` は既にある Host へつなぐだけで、Host を起動も停止もしない。
- ブラウザ公開中のアップデートでは、更新後の起動で Host へ接続してから公開を戻す。

#### Host の状態と Desktop の動作

ウィンドウは Host の状態によらず表示し、接続は裏で進める。

| 既定 DataRoot の Host     | Desktop の動作               |
| ------------------------- | ---------------------------- |
| 稼働中                    | 接続する                     |
| なし                      | 起動して接続する             |
| 停止処理中                | 終了を待ち、起動して接続する |
| 応答なし (Desktop が起動) | 強制終了し、起動し直す       |
| 応答なし (外部で起動)     | PID を表示し、利用者に委ねる |
| 起動・接続に失敗          | 理由と再接続ボタンを表示する |

### 2.2 実行モード

Host は正準状態を誰が所有するかによって 3 つの形態で動作する。DataRoot の排他所有権(DataRootLease)は常に単一の Host に限られ、稼働中の Host は `<data_root>/control/host.json` とユーザー単位の Registry へ接続先を公開する(接続契約は [ipc.md](ipc.md)「境界F」参照)。

| モード                                     | 状態の所有者                   | 要求の経路                                          |
| ------------------------------------------ | ------------------------------ | --------------------------------------------------- |
| Standalone (CLI)                           | CLI 自身の DataRootLease・保存 | Core と Host 部品を直接利用                         |
| `serve` (CLI・Desktop 管理)                | 起動したフォアグラウンド Host  | Host Control Server を公開                          |
| Attached (CLI・MCP・Desktop・`riffra web`) | 接続先 Host                    | `host.json` / Registry 経由で Control Server へ接続 |

---

## 3. ワークスペース構成と依存方向

コードベースは Cargo workspace(Rust)、npm workspace(TypeScript)、CMake(C++ 音声エンジン)で構成する。依存は上位から下位への一方向とし、下位層をクライアント形態から独立させる。

```mermaid
flowchart TD
    DESK["apps/desktop (Tauri + React)"] --> API["crates/riffra-api"]
    DESK --> CTRL["crates/riffra-control"]
    DESK --> VIS["packages/visual-renderer"]
    CLI["apps/cli"] --> RUN["crates/riffra-runtime"]
    CLI --> API
    CLI --> CTRL
    RUN --> API
    RUN --> HOSTC["crates/riffra-host"]
    RUN --> CTRL
    RUN --> CORE["crates/riffra-core"]
    RUN --> CAT["crates/riffra-catalog"]
    RUN --> SCORE["crates/riffra-score"]
    RUN --> ENG["crates/riffra-engine"]
    ENG --> API
    ENG --> CAT
    ENG --> HOSTC
    ENG --> CORE
    API --> CORE
    API --> CTRL
    SCORE --> API
    SCORE --> CAT
    SCORE --> HOSTC
    SCORE --> CORE
    CAT --> API
    CAT --> HOSTC
    HOSTC --> CORE
```

### 3.1 アプリケーションとパッケージ

| パス                        | 役割                                                                                       |
| --------------------------- | ------------------------------------------------------------------------------------------ |
| `apps/desktop/`             | React フロントエンド（PC 用画面・スマホ用画面とブラウザの入り口）と Tauri バックエンド     |
| `apps/cli/`                 | Standalone 編集、`riffra serve`、`riffra mcp`、`riffra web`、`--attach` 接続を提供する CLI |
| `packages/visual-renderer/` | Showcase と書き出し動画で共有する `VisualSnapshot` クエリと描画テーマ                      |
| `native/audio-engine/`      | リアルタイム音声・オフラインレンダー・スキャンの C++/JUCE 実装                             |

### 3.2 Rust クレート

| クレート         | 責務                                                                                                                           |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| `riffra-core`    | プラットフォーム非依存のドメインモデル、編集規則、検証・正準化、1 Project の正準状態と履歴(AppCore)                            |
| `riffra-host`    | DataRoot の排他所有、Project・版・作業状態・素材の永続化、可搬形式(`.riffra`)、ライブラリ索引、開かれた Project の共有状態セル |
| `riffra-catalog` | VST3 スキャン結果・プラグイン状態・内蔵音源とユーザー音源の解決カタログ                                                        |
| `riffra-score`   | Score YAML 言語のコンパイラと双方向変換、song folder の入出力、可視化スナップショットの生成                                    |
| `riffra-engine`  | 実行グラフ投影、ネイティブサイドカー監督、投影の調整、起動トランザクション                                                     |
| `riffra-api`     | Control Command 契約(コマンド表・params・output)とクライアント                                                                 |
| `riffra-control` | Local Host 間の接続基盤(Registry 探索、Pipe / Socket 通信、イベント配信)                                                       |
| `riffra-runtime` | Control Command の実行、正準コミット、Host の組み立てと合成                                                                    |

### 3.3 フロントエンドの構造

フロントエンド(`apps/desktop/src/`)は、画面骨格・機能別モジュール・共有セッション・純粋ドメイン関数・Host への通り道を分離し、表示状態と正準状態を混ぜない設計とする。

| 層         | 責務                                                                                              | 依存してよい層                                                              |
| ---------- | ------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------- |
| `web`      | ブラウザの入り口と、PC 用・スマホ用の画面の切り替え                                               | `app`、`mobile`、`session`、`native`、`shared`、`styles`                    |
| `app`      | PC 用の画面骨格、Workspace の組み立てと全体ショートカット。Desktop とブラウザで使う               | `features` 以下、`shared`、`styles`                                         |
| `mobile`   | スマホ用の画面                                                                                    | `features` の Showcase とクリップの描画、`session` 以下、`shared`、`styles` |
| `features` | 機能ごとの画面と固有状態(timeline / midi-editor / mixer / devices 等)                             | `session` 以下、`shared`、`styles`。`features` 同士は不可                   |
| `session`  | Host の写し・ローカル UI 状態・オンデマンド取得・コマンド送信（mirror / view / query / commands） | `native`、`model`、`shared`                                                 |
| `native`   | Host への通り道。Desktop は Tauri IPC、ブラウザは `riffra web` を使い、上の層には違いを見せない   | `model`                                                                     |
| `model`    | Rust から生成した型と純粋な計算関数(React・Tauri 非依存)                                          | なし                                                                        |
| `shared`   | ドメイン非依存の共通 UI 部品・汎用 hook・定数                                                     | `model`、`styles`                                                           |

`app` と `mobile` は触り方も一度に見せる量も違うため、別々に作り、互いに参照しない。`session` の内部実装は `@/session` 経由でのみ参照する。この層制約は `eslint.config.js` の `no-restricted-imports` で強制され、CI の `npm run verify:fast` / `npm run verify:node` で検証する。

### 3.4 C++ 音声エンジンの層

`native/audio-engine/src/` は 5 層に分け、自層以下のディレクトリへのみ `#include "..."` できる。

| 層  | ディレクトリ                                          |
| --- | ----------------------------------------------------- |
| L0  | `contract`、`concurrency`、`automation`               |
| L1  | `protocol`、`recording`                               |
| L2  | `effects`、`plugins`、`instruments`、`rig`、`preview` |
| L3  | `timeline`、`pipeline`、`render`、`device`            |
| L4  | `app`                                                 |

この層制約は `scripts/verify/cpp-deps.mjs` で強制され、CI の `npm run verify:fast` と `npm run verify:cpp` で検証する。

---

## 4. 状態の階層

制作状態は、上位の永続的な正準状態と、そこから生成する下位の実行状態に分かれる。上位が唯一の真実であり、下位の層が破棄されても上位の制作状態はそのまま残る。

```mermaid
flowchart LR
    SONG["曲の中身(今の版)"] -->|"投影"| GRAPH["実行グラフ"]
    WORK["作業状態"] -->|"投影"| GRAPH
    GRAPH -->|"prepare → commit"| PREP["準備済み実行状態(サイドカー)"]
    PREP -.->|"エディタ変更は正準コミットで反映"| SONG
    RIG["リグ(Host 所有)"] -->|"投影"| PREP
    PREP -.->|"エディタ変更を反映"| RIG
```

| 層               | 内容                                               | 正本       | 寿命                         |
| ---------------- | -------------------------------------------------- | ---------- | ---------------------------- |
| 曲の中身         | 曲の構造と演奏データ(変更ごとに版として履歴へ積む) | 今の版     | 永続化する                   |
| 作業状態         | 確認・録音・表示用の設定(版から独立して 1 つ保持)  | 唯一の正本 | 永続化する                   |
| 実行グラフ       | 曲の中身と作業状態から生成した実行設計             | 正準状態   | いつでも再構築する           |
| 準備済み実行状態 | サイドカーが音声実行のために保持する状態           | 実行グラフ | サイドカーの世代と共に消える |
| リグ             | Project から独立した即時演奏・監視用エフェクト列   | 唯一の正本 | 永続化する                   |

各エンティティの詳細な構造と履歴規則は [data-model.md](data-model.md)「Project とセッション」を参照。

---

## 5. 編集のライフサイクル

### 5.1 命令の確定フロー

制作状態を変更する命令は、すべて単一の順序で検証・永続化・公開される。正準状態が進むのはディスクへの保存が成功した後だけであり、通知と音声投影は同じ確定スナップショットから作る。

```mermaid
flowchart TD
    A["命令の受付(Desktop / ブラウザ / CLI / MCP)"] --> B["検証と正準化(riffra-core)"]
    B --> C["ディスクへ永続化"]
    C --> D["正準状態と履歴を原子的に交換"]
    D --> E["ライブラリ索引の更新"]
    D --> G["音声エンジンへの投影要求"]
    E --> F["変更イベントの通知"]
```

複合編集は確定前に候補状態を検証して 1 つの版として確定し、連続したつまみ操作などは短時間の変更を 1 つの版へ集約する。

### 5.2 書き込み権と同時実行制御

Project 単位の書き込み権により並行編集の競合を防ぐ。

| 命令の種類              | 書き込み権の取得方針                                                                     |
| ----------------------- | ---------------------------------------------------------------------------------------- |
| 通常の編集・照会        | 受付から後処理(索引・通知・投影要求)の完了まで書き込み権を保持する                       |
| 長時間命令(VST3 読込等) | 確定スナップショットで準備し、コミット直前に取得して Project ID とシーケンスの一致を検証 |
| Host 全体の参照         | 確定スナップショットを読み、書き込み権を取得せずに応答する                               |

### 5.3 イベントの配信

通知は接続の世代に紐づき、正準状態の変更イベントは Core の確定順序どおりに配信する([ipc.md](ipc.md)「境界B」)。メーターや再生位置のような高頻度の値は正準状態と切り離して独立イベントで送る。

---

## 6. 永続化と回復

### 6.1 ディスクの構成

```text
<data_root>/
├─ workspace.json            # Active Project の識別
├─ .riffra.lock              # DataRoot の排他所有
├─ projects/<project-id>/    # Project(UUID)
│  ├─ history.json           # 版の履歴の索引
│  ├─ work.json              # 作業状態
│  ├─ revisions/<n>.json     # 不変な版の文書
│  ├─ blobs/<sha256>.bin     # VST3 の状態と Score 本文
│  └─ cache/                 # 再生成できる書き出しキャッシュ
├─ runtime-state/            # 音声エンジンとの一時的な状態ファイル
│  ├─ blobs/<sha256>.vststate # Host からエンジンへ渡す生バイナリの VST3 状態
│  └─ incoming/<pid>/<uuid>.vststate # エンジンから Host へ渡す生バイナリの VST3 状態
├─ rigs/                     # Project に属さないリグ
├─ library/riffra.db         # ライブラリ索引(SQLite 読み取りモデル)
├─ recordings/               # 録音テイク(inbox / archive / library)
├─ assets/imports/           # 取り込んだ素材
└─ renders/                  # レンダリング出力
```

Desktop の既定 DataRoot はユーザーの `Music/Riffra` 配下とする。可搬形式(`.riffra`)と文書の版(`schemaVersion`)の契約は [data-model.md](data-model.md)「Project とセッション」「文書の版と識別子」を参照。

### 6.2 保存の保証と回復

保存はすべてアトミックな置換で行い、クラッシュ後も完全な旧内容または新内容のどちらかとして読めるようにする。版の文書は書き出し後に変更せず、履歴索引の置換を永続化点とする。

```mermaid
flowchart TD
    S["履歴索引を読む(破損時は版文書から再構築)"] --> V{"最新版が検証に合格?"}
    V -->|合格| OK["最新版を正準状態として採用"]
    OK --> W
    V -->|不合格| R["履歴を遡り最初に読める版を採用"]
    R --> W["作業状態を読む(破損時は既定値を使用)"]
    W --> N["復旧時は利用者へ通知"]
```

参照先ファイルが見つからない素材は欠落(Missing)として扱い、Project 自体の読み込みは継続する(参照整合の規則は [data-model.md](data-model.md)「素材(Asset)」参照)。

---

## 7. 横断機構

### 7.1 セーフモード

`--safe-mode` フラグまたは `RIFFRA_SAFE_MODE` 環境変数を指定すると、音声サイドカーの起動・デバイスアクセス・プラグイン読み込みを省略して起動する。外部デバイスやプラグイン起因のハングを切り分けるための診断モードであり、データの読み書き・ライブラリ操作・オフライン書き出しは通常モードと同一に動作する。

### 7.2 ライブラリ索引

ライブラリ(`library/riffra.db`)は素材・録音・セッション内容を検索・一覧化するための SQLite 読み取りモデルである。Host が単一の接続を保持して正準コミットに追従し(Project 名・メモの変化は即時、更新時刻だけの変化は間引いて反映)、お気に入りやタグなど利用者固有の整理情報は索引側に保持して Project の正準シーケンスから分離する。

### 7.3 バックグラウンドジョブ

VST3 スキャンとオフラインレンダリングはジョブとして非同期に監督し、進捗と完了状態を通知する。状態遷移は [data-model.md](data-model.md)「バックグラウンドジョブ」、実行詳細は [audio-engine.md](audio-engine.md)「オフラインレンダリング」「カタログと解決」を参照。
