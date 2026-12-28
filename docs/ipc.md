# Riffra IPC 契約

Riffra を構成するプロセス間、および Host と外部クライアントの間で交わす境界契約を定める。システム全体の構造は [architecture.md](architecture.md)、エンティティ定義は [data-model.md](data-model.md)、音声実行は [audio-engine.md](audio-engine.md) を参照。

## 目次

- [1. 境界の全体像](#1-境界の全体像)
- [2. Control Command 共通契約](#2-control-command-共通契約)
- [3. 境界A: Desktop シェルへの命令(WebView → Rust)](#3-境界a-desktop-シェルへの命令webview--rust)
- [4. 境界B: シェル → WebView イベント](#4-境界b-シェル--webview-イベント)
- [5. 境界C: 音声サイドカー](#5-境界c-音声サイドカー)
- [6. 境界D: オフラインレンダリング](#6-境界d-オフラインレンダリング)
- [7. 境界E: デバイスプローブとプラグインスキャン](#7-境界e-デバイスプローブとプラグインスキャン)
- [8. 境界F: Local Client と Riffra Host 制御](#8-境界f-local-client-と-riffra-host-制御)
- [9. 境界G: ブラウザと `riffra web`](#9-境界g-ブラウザと-riffra-web)

---

## 1. 境界の全体像

処理の性質に応じて 7 つの境界を使い分ける。低遅延の音声は C、一括オフライン処理は D、列挙・スキャンは E、Desktop 画面の往復は A・B、Host の外部操作は F、ブラウザへの公開は G が担う。

```mermaid
flowchart TB
    subgraph desktop["Desktop プロセス"]
        REACT["WebView"]
        TAURI["Tauri シェル"]
        REACT -->|"A: invoke"| TAURI
        TAURI -->|"B: event"| REACT
    end
    SERVE["Host (riffra serve)"]
    TAURI -->|"F: Pipe / Socket"| SERVE
    TAURI -->|"起動・stdin で停止"| WEB["riffra web"]
    TAURI -->|"公開設定 8447"| TS["Tailscale Serve"]
    BROWSER["ブラウザ (PC・スマホ)"] <-->|"G: HTTPS / WSS"| TS
    TS <-->|"HTTP / WS"| WEB
    WEB -->|"F: Pipe / Socket"| SERVE
    CLI["CLI / MCP / 外部クライアント"] -->|"F: Pipe / Socket"| SERVE
    CLI -->|"起動・停止"| WEB
    SERVE <-->|"C: JSON Lines"| ENGINE_SERVE["riffra-engine --serve"]
    SERVE -->|"D: JSON 1行"| ENGINE_RENDER["riffra-engine --render"]
    SERVE -->|"E: JSON 1行"| ENGINE_PROBE["riffra-engine --probe / --scan"]
```

| 境界 | 方向                      | 方式                                            | 用途                                                     |
| ---- | ------------------------- | ----------------------------------------------- | -------------------------------------------------------- |
| A    | WebView → Rust            | `invoke` (Tauri command)                        | すべての操作・編集・照会                                 |
| B    | Rust → WebView            | Tauri event                                     | 音声状態・メーター・トランスポート・ランタイム回復の通知 |
| C    | Rust ↔ 音声サイドカー     | 子プロセス stdin/stdout (JSON Lines)            | 投影・演奏・録音・MIDI・プレビュー・デバイス制御         |
| D    | Runtime → レンダー        | 子プロセス stdin/stdout (JSON 1 行)             | オフラインレンダリング(1 要求 1 プロセス)                |
| E    | Rust ↔ プローブ・スキャン | 子プロセス stdout (JSON 1 行)                   | デバイス・チャンネル列挙、VST3 スキャン                  |
| F    | 外部クライアント ↔ Host   | Named Pipe / Unix Domain Socket (長さ付き JSON) | Host の正準状態・Runtime 操作と Host event 購読          |
| G    | ブラウザ ↔ `riffra web`   | HTTPS / WSS(Tailscale Serve が終端)             | ブラウザの画面、命令の実行、通知と音の配信               |

子プロセスの stdout はプロトコル通信専用とする。VST3 を読み込む子プロセスは起動時に自身の標準出力を stderr へ切り離し、第三者コードの出力がプロトコル行へ混入するのを防ぐ。

---

## 2. Control Command 共通契約

Desktop(境界A)・ブラウザ(境界G)・Local Client(境界F)の制作操作は、単一の命令体系である Control Command に集約する。

| 性質     | 値                                       | 契約                                                                                                                 |
| -------- | ---------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| scope    | `host`                                   | Host 全体(状態・一覧・リグ・音声環境など)を対象とし、Project を特定せず実行する                                      |
|          | `project`                                | Active Project を対象とし、`expectedProjectId` で整合を検証する(Live Host では書き込み権を取得)                      |
|          | `project(long)`                          | VST3 読込などの長時間処理。準備時はスナップショットを読み、コミット直前に書き込み権・Project ID・sequence を照合する |
| executor | `canonical` (`read` / `mutation(batch)`) | 正準状態を参照・更新する。Standalone でも実行でき、`batch` は一括適用(`session.apply`)に含められる                   |
|          | `project`                                | Project の一覧・作成・切替・Import / Export を行う                                                                   |
|          | `runtime`                                | Live Host の音声・ジョブ実行環境を要する(Standalone では `runtimeUnavailable`)                                       |

params の Track と Bus は ID で指す。Score 由来のものは Score の楽器名・バス名でも指せ、Host がデコード前に ID へ置き換える。同じ文字列の ID があれば ID を優先する。

要求には送信元(`person` / `agent`)を必須とし、Host は送信元と命令名を版の記録へ残す。未知の命令や型不一致はデコード段階で `invalidRequest` として位置情報を返し、確定を伴う命令は自身が確定した `CanonicalState` と新しい `sequence` を返す。

---

## 3. 境界A: Desktop シェルへの命令(WebView → Rust)

WebView から Host への制作操作は `dispatch_control` 1 本に集約し、ウィンドウや接続管理などシェル固有の処理だけを個別命令として持つ。

| 命令グループ         | 責務                                                                                                   |
| -------------------- | ------------------------------------------------------------------------------------------------------ |
| `dispatch_control`   | Control Command を 1 件デコードし、接続中の Host で実行して結果を返す                                  |
| 初期同期と Host 接続 | `get_bootstrap_state` による初期状態取得、Host 接続状態の取得と再接続                                  |
| ファイル取込         | `import_midi_bytes` によるドロップ済み MIDI バイト列の一時保存と取り込み                               |
| アプリ更新           | 更新確認と適用。録音・書き出し中と、外部プロセスがインストール先の実行ファイルを使用中のときは拒否する |
| ブラウザ公開         | 公開状態の取得・開始・停止。Desktop シェルが Tailscale Serve と子プロセスの `riffra web` を管理する    |

UI 側の境界層では、低レベル IPC をドメイン単位の操作へ写像し、次の順序と安全性を保証する。

| 項目             | 契約                                                                                                         |
| ---------------- | ------------------------------------------------------------------------------------------------------------ |
| 世代と順序の検証 | 開始時と応答時の接続世代が一致し、`projectId` と `sequence` が現在より新しい結果だけを採用する               |
| 連続制御の集約   | 中間値を捨ててよい連続操作は最終値のみ送信し、値の試聴失敗時は確定値を再試聴してから確定する                 |
| 一時プレビュー   | ミキサーやエフェクトのドラッグ中プレビューは `CanonicalState` を更新する確定操作と分離し、Runtime だけに送る |
| 失敗の表現       | `NativeCommandError` (`code` / `message` / `details`) を返し、プログラム分岐は `code` と `details` で行う    |

---

## 4. 境界B: シェル → WebView イベント

Desktop の Active Project は初期 bootstrap と `ProjectActivationResult` で確定する。Host のイベントゲートは現在の接続世代のイベントだけを WebView へ届け、WebView 側は表示更新だけを担う。ブラウザ公開の状態は Desktop シェルが持ち、Host の接続世代には属さない。

| イベント                    | 意味                                                                                                                             |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `runtime-startup-finished`  | ランタイム初期化完了(セーフモードでは即通知)                                                                                     |
| `audio-status`              | デバイス・コールバック・安全ミュート理由・MIDI・Preview・音声診断の状態                                                          |
| `audio-meters`              | Project ID・入出力ピーク・0 dBFS 超過サンプル数・無効サンプル数・ミュート理由(Active Project と一致するフレームのみ採用)         |
| `transport-status`          | 再生状態・位置・audio clock・現役グラフの sample rate・適用済み命令番号・録音状態・instrument faults                             |
| `runtime-projection-status` | 非同期の投影状態(`queued` / `preparing` / `active` / `failed`)、現役投影の診断、世代・音声環境リビジョン                         |
| `runtime-restarted`         | サイドカー再起動(世代番号)。Rust が最新スナップショットを再投影する                                                              |
| `canonical-state-changed`   | GUI 以外の Host 操作を含む曲の中身・作業状態・シーケンス・履歴の変更                                                             |
| `recording-finalized`       | Native 処理後の録音 Asset 登録と Arrangement 確定の結果                                                                          |
| `project-state-changed`     | Project の削除・改名・Score からの再構築による一覧変更                                                                           |
| `project-activated`         | Project 切替の確定(作成・Import による切替を含み、一覧を同梱する。音声グラフの投影は非同期で進行)                                |
| `score-sync-status-changed` | リンクされた Score YAML の同期状態、対象 Project とパス、最新診断                                                                |
| `audition-status-changed`   | 版の試聴の状態、聴いている版と範囲、準備中の書き出しジョブ                                                                       |
| `rig-state-changed`         | Host 所有のリグ一覧、演奏中のリグ、最後に鳴らしたリグ                                                                            |
| `job-status-changed`        | バックグラウンドジョブの受付・進捗・終端を通知する。`BackgroundJobStatus` はジョブの種類(`kind`)ごとに型の定まる `result` をもつ |
| `browser-access-changed`    | Desktop シェルが管理するブラウザ公開の状態(`BrowserAccessState`)。画面は取得の応答と通知の revision を比べ、古い状態を捨てる     |

---

## 5. 境界C: 音声サイドカー

### 5.1 接続・プロトコル版・封筒

`riffra-engine --serve` は JSON Lines(stdin/stdout)で通信し、起動完了時にプロトコル版(`SIDECAR_PROTOCOL_VERSION: 9`)と初期 `AudioStatus` を含む `ready` イベントを 1 回送る。両方向とも契約スキーマに厳密に従う JSON だけを受理し、欠けうる値は `null` でキーを保持する。

```jsonc
// Rust → C++
{"requestId": 42, "command": {"lane": "ephemeral", "payload": {"type": "seekTimeline", "tick": 960}}}

// C++ → Rust (kind で response / error / event を区別)
{"kind": "response", "requestId": 42, "response": {"type": "transportAccepted", "commandSequence": 42}}
{"kind": "error", "requestId": 42, "error": {"kind": "...", "message": "...", "operation": "...", "details": {...}}}
{"kind": "event", "event": {"type": "transportStatus", "appliedCommandSequence": 42, ...}}
```

1 つの `requestId` に対する応答は `response` か `error` のちょうど 1 回とし、応答型の不一致はプロトコルエラーとして即座に失敗させる。通常命令とデバイス操作には待機タイムアウトを設け、時間のかかるグラフ準備は Rust 側が操作 ID・世代で進捗を管理する。プラグイン状態は本体を JSON に含めず、`stateFilePath` が指す生バイナリファイルで受け渡す。`--serve` は C++ 側の書き出し先として `--state-dir <data_root>/runtime-state/incoming/<pid>` を受け取る。

### 5.2 命令群と適用契約

命令は実行レーン(`lane`)ごとに分かれ、本体は `payload` に入る。レーンは命令が正準状態とどう関わるかを表し、サイドカー内での実行順序もレーンで決まる。

| レーン       | 主な命令                                                                                                                                                                                                                                                                                                                                        | 応答                                                                      |
| ------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| `projection` | `prepareTimelineSnapshot`、`commitTimelineSnapshot`、`discardTimelineSnapshot`、`waitForTimelineIdle`、`openRig`、`closeRig`                                                                                                                                                                                                                    | `timeline*Ack` / `rigAck`                                                 |
| `ephemeral`  | トランスポート(`playTimeline` 等)、MIDI(`*MidiListening`・`setLiveMidiTarget`・`*TrackMidi`)、一時値(`previewMasterGainDb`・`previewChannelMix`・`previewSendLevel`・`previewAutomationValue`・`setInternalEffectPreviewParams`・`previewDeviceParameter`)、出力タップ(`openOutputTap`・`closeOutputTap`)、エディタ開閉、試聴、録音、テイク比較 | `transportAccepted` / `mixAck` / `deviceAck` / `audioStatus` / 各対応応答 |
| `query`      | `status`、`getDeviceStatus`、`getDeviceParameters`、`getDeviceParameterValueForText`、`getDeviceParameterDisplayValue`、`getDevicePrograms`、`getPluginState`                                                                                                                                                                                   | 各対応応答                                                                |
| `lifecycle`  | `setEmergencyMute`、`setFeedbackProtection`、`resetOutputOverload`、`setEngineTransitionMute`、`recoverAudioDevice`、`setAudioDriver`                                                                                                                                                                                                           | `audioStatus`                                                             |

- `projection` は不変の版付き投影だけを運び、デバイスのパラメータ・バイパス・プログラム・状態はすべてこの経路で反映する。エディタ開閉・試聴と同じ直列キューで実行し、`query` は確定済みの現役グラフを読む
- `ephemeral` の一時値は現役グラフへの適用に留め、正準状態は変えない([audio-engine.md](audio-engine.md)「ミキサーの一時値」)。リアルタイムの一時値はキューを待たず即座に適用する
- Transport の受け付けは `transportAccepted` の `commandSequence` で返し、実適用は `transportStatus.appliedCommandSequence` で照合する([audio-engine.md](audio-engine.md)「トランスポート」)
- `setLiveMidiTarget` はライブ演奏先トラックを Runtime 状態に設定し、対象トラックの補償遅延だけを迂回する
- `openOutputTap` のあいだ、最終出力が `outputBlock` イベントで届く。ブロックは末尾の時計と聴き手の世代を持ち、`transport-status` と突き合わせられる。聴き手を置き換えると世代が進み、古い世代のブロックは捨てられる。聴き手と消音の規則は [audio-engine.md](audio-engine.md)「ブラウザへの出力」を参照
- `getPluginState` は捕捉した状態とその時点の編集トークン(`editToken`)を返す。表示文字列の数値化(`nearest` で最も近い到達可能値)はプラグインへの問い合わせだけで行う
- 録音停止の応答は受理を示し、適用後の状態は `audioStatus`、確定結果は `recordingComplete` で届く([audio-engine.md](audio-engine.md)「録音の実行」)

### 5.3 エラーと出力レーン

`error` と `fault` は共通の形式(`kind` / `message` / `operation` / `details`)をもち、排他中の再試行可能エラー(`timelineBusy`)や契約違反(`timelineContract`)などを区別する。Rust は解釈できない行も診断へ記録してプロセスを継続する。

C++ からの出力は配信特性に応じて 4 レーンへ分かれる(`response`・`error` は `control` レーンを通る)。取り出す順は `control`、出力ブロック、`state`、`telemetry` とする。

| レーン      | 配送保証                                | 主なイベント                                                                             |
| ----------- | --------------------------------------- | ---------------------------------------------------------------------------------------- |
| `control`   | 順序保証バリア(滞留 `telemetry` を破棄) | `ready`、`fault`、`recordingComplete`                                                    |
| `output`    | 上限 10 個で古いものを破棄              | `outputBlock`                                                                            |
| `state`     | キーごとに最新 1 件へ合流               | `audioStatus`、`pluginStateObserved`(エディタを閉じたときの最終観測は合流せず順序を保つ) |
| `telemetry` | 損失を許容する高頻度配信                | `audioMeters`、`transportStatus`                                                         |

---

## 6. 境界D: オフラインレンダリング

Host のレンダリングジョブは要求ごとに `riffra-engine --render` を 1 プロセス起動し、Realtime と同じ実行グラフを渡す。

| 項目       | 契約                                                                                                                |
| ---------- | ------------------------------------------------------------------------------------------------------------------- |
| 要求・応答 | stdin へ JSON 1 行(`renderTimelineOffline`・`protocolVersion: 7`)を送り、stdout から完了またはエラーを 1 行受け取る |
| 取消と異常 | Host は要求中 stdin を開き続け、クローズでキャンセルを伝える。異常終了や応答不一致時は途中出力の WAV を破棄する     |

出力レベル・測定・ラウドネス目標の規則は [audio-engine.md](audio-engine.md)「オフラインレンダリング」を参照。

---

## 7. 境界E: デバイスプローブとプラグインスキャン

デバイス列挙と VST3 スキャンは `--serve` セッションから独立した単発プロセスとして実行し、Runtime の調停機構でタイムアウト管理する。デバイス列挙は同時要求を 1 回の実行に合流させ、直近 5 秒の結果を再利用する(利用者の明示的な再取得は再実行する)。VST3 検証は 1 プラグイン 1 プロセスのまま、CPU 数に応じた最大 4 並列で実行する。

| 起動引数                                      | 応答                             | 用途                             |
| --------------------------------------------- | -------------------------------- | -------------------------------- |
| `riffra-engine --probe`                       | `audioDeviceProbe` 1 行          | ドライバ・デバイスの列挙         |
| `riffra-engine --probe-channels <...>`        | `deviceChannels` 1 行            | 指定デバイスのチャンネル構成     |
| `riffra-engine --scan <vst3-path>`            | `pluginScanResult` 1 行          | VST3 の列挙・ロード検証          |
| `riffra-engine --validate-load <vst3-path>`   | `pluginLoadTestResult` 1 行      | VST3 のロード検証                |
| `riffra-engine --probe-sidechain <vst3-path>` | `pluginSidechainCapability` 1 行 | サイドチェーン入力の能力検証     |
| `riffra-engine --describe-parameters <...>`   | `pluginParameters` 1 行          | プラグインパラメータと状態の照会 |

失敗時は既存設定を変更せず終了コードと抜粋ログで原因を返し、スキャン出力は stdout 全体を単一 JSON として検証して不正出力を隔離する。

`--render`・`--scan`・`--probe` は Linux の `DISPLAY` 未設定環境でも動作する。GUI を必須とする VST3 を扱う場合は `xvfb-run` で実行する。

---

## 8. 境界F: Local Client と Riffra Host 制御

Desktop の接続管理、CLI(`riffra`)、MCP サーバー(`riffra mcp`)、`riffra web` は同じ Host Control Server 境界を使う。接続時は `hello` フレームで `command`(要求と応答)、`events`(通知購読)、`output`(音声エンジンの最終出力)の役割を宣言する。

```json
{"type":"hello","role":"command"}
{"type":"hello","role":"events"}
{"type":"hello","role":"output","silenceDevice":true}
```

`output` 接続だけは、`hello` のあとを JSON ではなくバイト列で送る。数値はリトルエンディアンとする。フレームのエンコードと検証は `riffra-control` の共通契約を使う。

| フレームの長さ | 内容                                                                                                                                                    |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 0              | 接続の確認                                                                                                                                              |
| 1              | 終わりの知らせ。値 `1` は別の聴き手に置き換えられたことを表す                                                                                           |
| 16 以上        | サンプルレート(`u32`)、`clockGeneration` の下位(`u32`)、`audioClockSample`(`u64`)、続けて 16-bit ステレオ交互配置のサンプル。時計はブロックの末尾の位置 |

| 項目               | 契約                                                                                                                                                                                                                                                                                            |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 探索と接続         | CLI・MCP・`riffra web` は `host.json` / current-user registry、Desktop は自身の DataRoot の `host.json` から探索する。再接続時は新接続の準備後に世代を更新し、旧接続の遅延イベントを破棄する                                                                                                    |
| 起動と終了         | Host を起動・停止する側は [architecture.md](architecture.md)「2.1 プロセス構成」に従う                                                                                                                                                                                                          |
| DataRoot の競合    | 使用中の DataRoot では `riffra serve` が終了コード 3 で終わる                                                                                                                                                                                                                                   |
| 停止処理           | プラグイン状態の保存を含めて 60 秒以内。その間の要求には `hostUnavailable` を返す                                                                                                                                                                                                               |
| タイムアウト       | 通常 60 秒、プラグイン状態 I/O は 180 秒。該当する要求だけが失敗し、Host は接続中のまま扱う                                                                                                                                                                                                     |
| フレーム上限       | 256 MiB の UTF-8 JSON                                                                                                                                                                                                                                                                           |
| 接続の再利用       | 標準タイムアウトの通常コマンドはハンドシェイク済みの `command` 接続を最大 4 本再利用し、拡張タイムアウトの長時間コマンドは専用接続を開く。失敗した接続は再利用せず破棄し、再利用接続の初回通信が即時切断された場合のみ新規接続で 1 回再試行する                                                 |
| プロジェクト固定   | Project に紐づく要求は `expectedProjectId` で対象を固定し、Live Host は欠落を `invalidRequest`、不一致を `conflict` として扱う                                                                                                                                                                  |
| 軽量照会と正準取得 | `session inspect` / `track list` / `device inspect` / `music.note.*` で構造を把握し、全体取得には `session get` / `plugin.state.get` を使う。`session get` と正準状態の応答は VST3 プラグイン状態の本体を含まず、デバイス ID ごとの短いハッシュを返し、状態本体は `plugin.state.get` で取得する |
| 原子的な一括編集   | `session.apply` で複数操作を 1 回の変更として確定し、長時間命令中の状態競合は `conflict` で中止する                                                                                                                                                                                             |
| 非同期ジョブ       | `render.*` と `analysis.measure` は Job ID を返し、`job get` / `job cancel` で制御する。`audition.start` の書き出しは試聴状態の `jobId` で追う。失敗時は中間生成物を破棄する                                                                                                                    |

| エラーコード         | 発生条件                                                              |
| -------------------- | --------------------------------------------------------------------- |
| `invalidRequest`     | 入力形式・`params`・型・未知コマンド・`expectedProjectId` 欠落が不正  |
| `commandFailed`      | Core・Host・保存処理が失敗                                            |
| `conflict`           | `expectedProjectId` 不一致、または長期命令の実行中に正準状態が変化    |
| `hostUnavailable`    | Attached クライアントが Host へ接続できない、または Host が停止処理中 |
| `runtimeUnavailable` | Safe Mode や Standalone など、要求された Runtime を利用できない       |

---

## 9. 境界G: ブラウザと `riffra web`

`riffra web` は稼働中の Host を 1 つの URL でブラウザに公開する。制作状態もブラウザ専用の編集命令も持たず、操作は人(`person`)の Control Command として転送する。

`riffra web` は Desktop が子プロセスとして起動するか、画面のない PC では CLI から起動する。Desktop は `--managed-by-stdin` を付け、stdout の `riffra web ready` で待ち受けの開始を知り、stdin を閉じて終了を伝える。Desktop が異常終了しても stdin が切れるため、`riffra web` だけが残ることはない。

Desktop は待ち受けの開始後に、Tailscale Serve の 8447 番を `riffra web` へ向ける。8447 番に別の用途の設定があるときは開始に失敗し、その設定を変更しない。

| 経路                                | 内容                                                              |
| ----------------------------------- | ----------------------------------------------------------------- |
| `GET /`、`/assets/*`、manifest など | 画面。`RIFFRA_WEB_ROOT`、または実行ファイル隣の resource から配る |
| `POST /api/commands`                | 命令                                                              |
| `GET /api/events`                   | 通知の WebSocket                                                  |
| `GET /api/output`                   | 音の WebSocket。`?silenceDevice=<bool>` で PC の消音を指定する    |

### 9.1 公開する範囲

すべての命令を `riffra-api` の `WebAccess` 分類で `Allowed` と `ComputerOnly` に分け、`ComputerOnly` は拒否する。画面も同じ範囲の操作を隠す([ui-ux.md](ui-ux.md)「PC の前でだけ使う操作」)。

| 規則                               | 理由                                                      |
| ---------------------------------- | --------------------------------------------------------- |
| PC のファイルのパスを受けない      | 離れた場所から PC のファイルを読み書きさせない            |
| PC の機材・設定・Host を動かさない | PC の前の人に断りなく、録音・走査・停止などを始めさせない |
| ドラッグ中の一時値を受けない       | 確定の前に通信が切れると、保存した値と違う音が残る        |
| Project ID を必須とする            | 端末の表示と違う曲を編集させない                          |

### 9.2 要求の確認

待ち受けは loopback だけとし、暗号化と証明書は Tailscale Serve に委ねる。静的ファイルを含むすべての要求に次を確かめ、外れた要求には理由を区別できない同じ拒否を返す。

| 確かめるもの                                   | 防ぐこと                                                           |
| ---------------------------------------------- | ------------------------------------------------------------------ |
| `Host`、書き込みと WebSocket の `Origin`       | 無関係なページが、loopback や DNS の付け替えを通じて要求を送ること |
| Tailscale Serve が付ける、許可した利用者の名前 | 許可していない利用者の接続。名前の付かないタグ付きの端末も拒否する |

### 9.3 通知と音

どちらの WebSocket も Host への接続を 1 本ずつ持ち、開いていることが Host とつながっていることを表す。応答のない端末は 15 秒以内に切る。

| 項目           | 通知                              | 音                                           |
| -------------- | --------------------------------- | -------------------------------------------- |
| 端末が遅いとき | Host の購読が切れ、全体を取り直す | 古いブロックから捨てる                       |
| 切れたあと     | つなぎ直し、全体の状態を取り直す  | 別の端末に置き換えられた(`4001`)ときは止まる |

端末の音は PC より遅れて鳴るため、ブラウザは音の時計と突き合わせ、その音が実際に鳴る時刻まで `transport-status` を待たせる。位置を動かした直後は、移動前の状態を捨てる。
