# Riffra IPC 契約

本書はRiffraを構成するプロセス同士、およびHostと外部クライアントの間で交わす契約を定める。各境界で何を運び、どう応答し、どう失敗を伝えるかを扱う。各命令のパラメータと応答の全フィールドはコードを真実源とし、型の同期とフィクスチャの運用は test-strategy.md が担う。システム全体の構造は architecture.md、音声実行の設計は audio-engine.md、エンティティの定義は data-model.md を参照。

## 1. 境界の全体像

```mermaid
flowchart TB
    subgraph desktop["Desktopプロセス(1つ)"]
        REACT["WebView React<br/>src/native/"]
        TAURI["Tauriシェル(Rust)<br/>HostConnectionManager"]
        EMB["Host(riffra-runtime)<br/>Embedded"]
        REACT -->|"A: 命令(invoke)"| TAURI
        TAURI -->|"B: イベント(listen)"| REACT
        TAURI -->|"Embedded: プロセス内"| EMB
    end
    SERVE["Host(riffra-runtime)<br/>riffra serve"]
    TAURI -->|"F: Attached切替時"| SERVE
    EMB <-->|"C: JSON Lines(stdin/stdout)"| AUDIO["riffra-audio --serve<br/>常駐・音声"]
    SERVE <-->|"C"| AUDIO
    EMB -->|"D: JSON 1行"| RENDER["riffra-render<br/>オフラインレンダリング"]
    EMB -->|"E: JSON 1行"| PROBE["riffra-audio --probe系<br/>riffra-plugin-scan"]
    CLI["riffra --attach などの<br/>外部クライアント"] -->|"F: パイプ・ソケット<br/>command接続 + events接続"| SERVE
```

| 境界 | 方向                              | 方式                                                  | 用途                                                     |
| ---- | --------------------------------- | ----------------------------------------------------- | -------------------------------------------------------- |
| A    | WebView → Rust                    | `invoke`(Tauri command)                               | すべての操作・編集・照会                                 |
| B    | Rust → WebView                    | Tauri event                                           | 音声状態・メーター・トランスポート・ランタイム回復の通知 |
| C    | Rust ↔ riffra-audio               | 子プロセスの stdin/stdout(JSON Lines)                 | 投影・演奏・録音・MIDI・プレビュー・デバイス制御         |
| D    | Runtime → riffra-render           | 子プロセスの stdin/stdout(JSON 1行)                   | オフラインレンダリング(1要求1プロセス)                   |
| E    | Rust ↔ riffra-audio / plugin-scan | 子プロセスの stdout(JSON 1行)/ 引数                   | デバイス・チャンネル列挙、VST3スキャン                   |
| F    | 外部クライアント ↔ Host           | Windows Named Pipe / Unix Domain Socket(長さ付きJSON) | Hostの正準状態・Runtime操作とHost event購読              |

使い分けの基準は次の通りである。低遅延の音声は C、時間のかかる一括処理は D、列挙は E、WebView操作は A。Fの利用者はHostの外部操作に限る。

子プロセスの stdout はプロトコル専用である。VST3を読み込む起動(`riffra-audio --serve`、`riffra-render`、`riffra-plugin-scan`)では、起動時にプロセス自身の出力をstderrへ切り離し、第三者コードの出力とプロトコル行を分離する。切り離しに失敗した起動は、プラグインを読み込む前にプロセスごと失敗となる。Rust側がプロトコルとして読むのはstdoutだけである。

---

## 2. 境界A: Tauri命令(WebView → Rust)

### 2.1 命令の構成

WebViewからHostへの操作は、すべて `dispatch_control` 1本で送る。Tauri命令として個別に持つのは、Desktop shellが所有する処理である。

| 命令                                                                                | 責務                                                                                         |
| ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| `dispatch_control`                                                                  | Control Command(§2.2)を1件デコードし、接続中のHostで実行して結果の `value` を返す            |
| `get_bootstrap_state`                                                               | CanonicalState・ProjectState・プラグイン一覧・セーフモード・復旧したかどうかの初期状態を返す |
| `get_host_connection_state` / `list_local_hosts` / `switch_host` / `reconnect_host` | Hostの選択・切替・再接続                                                                     |
| `import_midi_bytes`                                                                 | ドロップされたMIDIバイト列を一時ファイルへ書き出し、`asset.import-midi` で取り込む           |

全命令は `lib.rs` の `invoke_handler` が真実源である。

### 2.2 Control Command

Hostに頼める操作(Control Command)は、`riffra-runtime` の `api` モジュールにある表(`api/table.rs`)で1回だけ定義する。表の1行は、命令名・Params型・結果型・性質を持つ。Standalone dispatcher、Live Host、CLI、Desktopはすべてこの表から生成された型を使い、命令名の文字列リストを持つ場所は表だけである。

| 性質     | 値                                      | 意味                                                                                                                               |
| -------- | --------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| scope    | `host`                                  | `expectedProjectId` を要求しない                                                                                                   |
|          | `project`                               | Active Projectに紐づき、`expectedProjectId` を要求する。Live HostではProjectの書き込み権を取る                                     |
|          | `project(long)`                         | 準備時は確定スナップショットを読み、コミット直前に書き込み権とProject ID・sequenceを照合する長時間処理(VST3のロードを伴う編集など) |
| executor | `canonical`(`read` / `mutation(batch)`) | 正準状態を読む・変える。Standaloneでも実行でき、`batch` の命令は `session.apply` に含められる                                      |
|          | `project`                               | Project containerの一覧・作成・切替・Import / Export                                                                               |
|          | `runtime`                               | Live HostのRuntimeを要する。Standaloneは `runtimeUnavailable` を返す                                                               |

- 要求は送信元（`person` / `agent`）を必ず持つ。欠落した要求は `invalidRequest` になる。Desktopは `person`、CLIとMCPは `agent` を送り、Hostは送信元と命令名を版の記録に残す
- 要求は最初に `ControlCommand::decode` で型付きの命令になる。未知の命令名、未知のParamsキー、型の不一致は `invalidRequest` となり、`details` にJSON Pointer形式の `path`、配列要素の `index`、小さな値の `value` が付く
- 正準状態を変える命令は `arrangementMutation`(`session.apply` は `batchMutation`)を返す。結果の `type` は `ControlOutput` のvariant名である
- `rig.*` はHost所有のリグを扱う `host` scope の `runtime` 命令である。Project IDを取らず、Standaloneでは `runtimeUnavailable` を返す。結果はリグ一覧、演奏中のリグ、最後に鳴らしたリグを持つ `rigState` で、`rig.editor.open` だけは `ok` を返す
- 内蔵エフェクトは `effect.add` と `rig.effect.add` の `native` 指定で追加し、複数パラメータの変更は `effect.native.set` で1コミットにまとめる。ドラッグ中の値は `effect.native.preview` で実行インスタンスへ送り、正準状態を変えない
- TypeScriptの `ControlCommand`(`{ command, params }` のunion)と `ControlCommandResults`(命令名 → 結果型)はRustから生成する(`npm run gen:types`)

### 2.3 エラー規約

- 失敗は `NativeCommandError` として `code`、`message`、`details` を返す。`message` は表示に専念し、UIの分岐は `code` と `details` で行う
- Native音声エラーは `kind`、`operation`、`details` を保ったまま `NativeAudioError`、Hostの `ProtocolError`、Tauriの `NativeCommandError` へ渡る。境界をまたいでも構造化情報は保たれる
- セーフモード中の音声系・プラグイン系命令は明示エラーを返す(architecture.md「セーフモード」)
- 要求が失敗したとき、応答には現在の状態と失敗の両方が含まれる
- 制作状態を変更する命令の応答に含まれる `CanonicalState` は、その操作自身が確定したスナップショットである。`projectId`、`sequence`、曲の中身、作業状態、履歴を一体として返す

```json
{
  "code": "commandFailed",
  "message": "requested audio device was rejected",
  "details": {
    "domain": "nativeAudio",
    "kind": "deviceRejected",
    "operation": "audio.setDriver",
    "details": { "driver": "ASIO", "device": "Unavailable" }
  }
}
```

### 2.4 UI呼び出しの順序

- 確定順序はCoreとHostのProject書き込み権が管理する。フロントエンドは状態を反映する入口で `CanonicalState.projectId` が現在のActive Projectと一致し、sequenceが受け入れ済みの値より新しい場合だけ採用する
- 編集結果は共通の確定処理で正準状態へ反映し、状態の採否にかかわらず投影失敗を通知する
- 中間値を捨ててよい連続制御は `dispatchLatestControl` で集約し、最終値のみ送信する。集約された待機者には同一の確定応答を返す
- 値の試聴は間引いて直列に送り、確定は1操作につき1回だけ行う。試聴に失敗した場合は、確定値をもう一度試聴してから確定する
- ブラウザプレビューでは専用の NativeApi が読み取りに空の状態を返し、それ以外の操作を reject する

---

## 3. 境界B: シェル → WebViewイベント

DesktopのActive Projectは初期bootstrapと `ProjectActivationResult` で確定する。`ProjectState` の一覧応答と名称更新イベントは一覧情報を更新し、現在のActive Project IDを維持する。

| イベント                    | ペイロード                | 意味                                                                                                                                                                                             |
| --------------------------- | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `runtime-startup-finished`  | `RuntimeStartupFinished`  | スタートアップ時のランタイム初期化完了(セーフモードでは即通知)                                                                                                                                   |
| `audio-status`              | `AudioStatus`             | デバイス、コールバック、安全ミュート理由、MIDI、Preview、音声診断の状態                                                                                                                          |
| `audio-meters`              | `AudioMeterFrame`         | Project ID、入力・出力ピーク、無効サンプル数、ミュート理由(高頻度)                                                                                                                               |
| `transport-status`          | `TransportStatus`         | Transportの状態と再生位置、audio clock、現役グラフのsample rate、適用済み命令番号、録音状態、armed track、instrument faults                                                                      |
| `runtime-projection-status` | `RuntimeProjectionStatus` | 非同期のランタイム投影状態、現役投影の診断、エラーコード、世代・音声環境revision(queued / preparing / active / failed)                                                                           |
| `runtime-restarted`         | `RuntimeRestarted`        | サイドカー再起動(世代番号)。RustがCoreの最新スナップショットを再投影する                                                                                                                         |
| `canonical-state-changed`   | `CanonicalState`          | GUI以外のHost操作を含む曲の中身、作業状態、シーケンス、履歴の変更                                                                                                                                |
| `recording-finalized`       | `RecordingFinalized`      | Native処理後の録音Asset登録とArrangement確定の完了結果                                                                                                                                           |
| `project-state-changed`     | `ProjectState`            | Projectの作成・改名・Importによる一覧の変更                                                                                                                                                      |
| `project-activated`         | `ProjectActivationResult` | Project切替の確定。Active Projectの一覧、CanonicalState、復旧したかどうかを一括で通知する。音声グラフの投影はこの通知を待たずに非同期で進み、進捗と成否は `runtime-projection-status` で通知する |
| `score-sync-status-changed` | `ScoreSyncStatus`         | リンクされたScore YAMLの同期状態(未リンク / 正常 / 未反映 / 保留 / 読み込み中 / 失敗)、対象Projectとパス、受理したsequence、最新の診断                                                           |
| `audition-status-changed`   | `AuditionStatus`          | 版の試聴の状態(停止 / 準備中 / そのまま鳴らす / 書き出して鳴らす)、聴いている版と範囲、準備中の書き出しジョブ                                                                                    |
| `rig-state-changed`         | `RigState`                | Host所有のリグ一覧、演奏中のリグ、最後に鳴らしたリグ。Projectの正準状態とは独立して変更される                                                                                                    |

`audio-meters` はRuntime投影が属する `projectId`、`outputPeakLeft` / `outputPeakRight`、`trackMeters` と `busMeters`(チャンネルID、左右Peak/RMS)を含む。Desktopは現在のActive Projectと `projectId` が一致するframeだけを採用し、Project切替後は旧Projectの値が描画状態へ戻ることがない。高頻度メーターのTrackデータは、低頻度 `audio-status` の到着でも保持される。

Desktopのイベントゲートは現在の接続世代のイベントだけをWebViewへ送る。接続切替の後に旧世代のイベントが届くことはない。WebView側の購読は表示更新に限る。

---

## 4. 境界C: 音声サイドカー(riffra-audio)

### 4.1 接続とフレーミング

- 起動: `riffra-audio --serve`。Hostが起動ごとに世代番号を採番し、`ready` イベント(§4.3)を `SIDECAR_READY_TIMEOUT` まで待つ
- 送受信: JSON Lines(1命令 = stdin 1行、1メッセージ = stdout 1行)。stderrは診断ログ専用である
- 型の真実源: Rustの `crates/riffra-runtime/src/audio/wire/` と `crates/riffra-runtime/src/execution/contract.rs`。ここから `contracts/schema/contracts.schema.json` と C++の wire 構造体・厳密JSONコーデック（`native/audio-engine/src/contract/generated/`）を `npm run gen:contracts` で生成する。両者は `contracts/sidecar/` と `contracts/execution-graph/` の契約フィクスチャで固定する(test-strategy.md「契約の検証」)
- 厳格性: 両方向とも契約どおりのデータだけを受け入れる。必須キーの欠落、未知のキー、型の不一致、範囲外の値はすべて契約違反として扱う。値が欠けうるフィールドは常にキーを持ち、欠けていることを `null` で表す

### 4.2 封筒

```jsonc
// Rust → C++: requestId(1以上の整数)と命令本体
{"requestId": 42, "command": {"type": "seekTimeline", "tick": 960}}

// C++ → Rust: kindで応答・失敗・イベントを区別する
{"kind": "response", "requestId": 42, "response": {"type": "transportAccepted", "commandSequence": 42}}
{"kind": "event", "event": {"type": "transportStatus", "appliedCommandSequence": 42, ...}}
{"kind": "error", "requestId": 42, "error": {"kind": "...", "message": "...", "operation": "...", "details": {...}}}
{"kind": "event", "event": {"type": "audioMeters", ...}}
```

- `response` と `error` は必ず `requestId` を持つ。ロードの受付・進捗イベント `timelineLoadProgress` も対応する `requestId` を持つ。Transportの応答はキューへの受け付けを示し、状態は独立した `transportStatus` eventで送る。要求に紐づかない失敗は `fault` イベントで送る
- 1つの要求に対する応答は `response` か `error` のちょうど1回である。応答のないまま要求が破棄された場合は `noResponse` の `error` を送る
- 命令ごとの応答型は1つに決まる。`requestId` で要求を相関し、期待と異なる型の応答はその要求をプロトコルエラーで即座に失敗させ、Hostの状態へ反映しない。中身を持たない完了応答も命令の分類ごとに別の型とし、取り違えを型の不一致として検出する
- 通常の応答は `COMMAND_ACK_TIMEOUT`、デバイス操作は `AUDIO_DEVICE_COMMAND_TIMEOUT` で待機を制限する。`prepareTimelineSnapshot` に全体の固定期限はなく、Rustが操作ID・世代・工程を管理し、nativeの完了応答後に音声構成を切り替える。呼び出し元の待機終了はロードを取り消さない

### 4.3 起動とプロトコル版

- サイドカーはデバイスの接続後、最初のメッセージとして `ready` イベント(`protocolVersion` と初期 `AudioStatus`)を1回だけ送る。版は両言語の `SIDECAR_PROTOCOL_VERSION`(`5`)で一致させる
- Rustは `ready` を受けたときだけその世代をreadyにする。版が異なる世代と、`ready` の前に終了したプロセスは起動失敗として扱う
- 版の確認は `ready` に一本化され、個々の命令は版を持たない

### 4.4 命令と応答

| 分類             | 命令                                                                                                                                  | 応答                                                         |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------ |
| 状態照会         | `status`                                                                                                                              | `audioStatus`                                                |
| デバイス・安全   | `recoverAudioDevice`、`setAudioDriver`、`setEmergencyMute`、`setFeedbackProtection`、`setEngineTransitionMute`、`previewMasterGainDb` | `audioStatus`                                                |
| 投影             | `prepareTimelineSnapshot`、`commitTimelineSnapshot`、`discardTimelineSnapshot`、`waitForTimelineIdle`                                 | `timelineAck`(prepare / commit / discard)、`timelineIdleAck` |
| トランスポート   | `setTransportStarting`、`playTimeline`、`pauseTimeline`、`stopTimeline`、`seekTimeline`                                               | `transportAccepted`                                          |
| 録音             | `startArrangeRecording`、`stopArrangeRecording`                                                                                       | `audioStatus`                                                |
| MIDI             | `enableMidiListening`、`disableMidiListening`、`setLiveMidiTarget`                                                                    | `audioStatus`                                                |
|                  | `sendTrackMidi`、`panicTrackMidi`                                                                                                     | `midiAck`                                                    |
| Mixer/プラグイン | `setChannelMix`、`setSendLevel`                                                                                                       | `mixAck`                                                     |
|                  | `setDeviceBypassed`、`setDeviceParameter`、`setPluginState`、`openPluginEditor`、`closePluginEditor`                                  | `deviceAck`                                                  |
|                  | `getDeviceStatus`、`getDeviceParameters`、`getDevicePrograms`                                                                         | `deviceStatus`、`deviceParameters`、`devicePrograms`         |
|                  | `getPluginState`、`setDeviceProgram`                                                                                                  | `pluginState`、`deviceProgramChanged`                        |
| 内蔵エフェクト   | `setInternalEffectPreviewParams`                                                                                                      | `deviceAck`                                                  |
| プレビュー       | `previewSample`、`previewInstrument`、`stopPreview`、`stopInstrumentPreview`、`openPluginAudition`                                    | `audioStatus`                                                |
| リグ             | `openRig`、`closeRig`、`openRigEditor`、`closeRigEditor`                                                                              | `rigAck`                                                     |
| テイク比較       | `startTakeComparison`、`switchTakeComparisonVariant`、`stopTakeComparison`                                                            | `audioStatus`                                                |

命令の意味で表から補充すべき点は次です。設計の詳細は各所で正本を辿ってください。

| 対象                  | 契約                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| --------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Transportの照合       | `transportAccepted` は受け付けと `commandSequence` を返し、適用済み番号は `transportStatus.appliedCommandSequence` で分かる(適用順序の設計は audio-engine.md「トランスポート」)                                                                                                                                                                                                                                                                                                                                                        |
| パラメータ読み書き    | `getDeviceParameterValueForText` は値を変更せず表示文字列からの変換結果だけ返す。`getDeviceParameters` は制御側で最新のPlugin metadataを取得して返す。`device.parameter.set` は `value` または `display` の一方だけを受け付ける(識別・変換・確定条件は audio-engine.md「パラメータと状態」)                                                                                                                                                                                                                                            |
| 内蔵エフェクト        | `device.parameter.list`・`device.parameter.get`・`device.parameter.format` はカタログから応答し、実行状態の反映を待たない。単位ラベルはカタログの単位から作り、`%`・`:1`・`°` は値に空白を入れずに付ける（`90°`）。`device.parameter.set` は正規化値だけを受け付け、物理値は `effect.native.set` で変更する。`setInternalEffectPreviewParams` はカタログ順の物理値を実行インスタンスへ直接送り、正準状態を変えない。`setPluginState`・`getPluginState`・`setDeviceProgram` などのVST3専用命令は内蔵エフェクトを対象にできない          |
| プラグイン解決        | `effect.add` は `native`・`pluginPath`・`pluginId` のいずれか1つ、`instrument.vst3.set` は `pluginPath` または `pluginId` の一方だけを受け付ける(カタログ解決は audio-engine.md「カタログと解決」)                                                                                                                                                                                                                                                                                                                                     |
| Mixer一時値           | `setChannelMix`(Track・BusのGain/Pan)と `setSendLevel`(通常Send / SidechainSendのLevel)は一意なIDで現役Graphへ一時適用し `mixAck` を返す。正準値のコミットは意味しない。Host入口は `mixer.channel.preview`、`mixer.send.preview`、`mixer.sidechain.preview`、`audio.master-gain.preview`(設計は audio-engine.md「ミキサーの一時値」)                                                                                                                                                                                                   |
| Owner指定             | Effect・Device・Plugin State・Preset・Editor操作は `owner` で所有者を表す: Track `{"kind":"track","id":"..."}`、Group・Return `{"kind":"bus","id":"..."}`、Master `{"kind":"master"}`。Instrument割り当てと演奏はTrack専用。Editorイベント `pluginStateChanged` / `pluginParameterChanged` も同じOwner参照を含み、Hostが正準状態へ保存する                                                                                                                                                                                             |
| Sidechain能力照会     | `device.inspect` の `capabilities.sidechain` は `deviceStatus.capabilities.sidechain` の投影で、利用可否・Mono/Stereo対応・チャンネル数・不可の理由を返す。Instrumentは接続先にならない                                                                                                                                                                                                                                                                                                                                                |
| Desktopの編集経路     | Devices画面は `device.inspect`、`device.parameter.list/get/set`、`plugin.preset.list/get/set` を使う。編集結果は正準状態へ適用し詳細を再取得する                                                                                                                                                                                                                                                                                                                                                                                       |
| エディタを閉じる      | `closePluginEditor` は開いているTrack Deviceのエディタを閉じ、状態を取り直してから応答する。エディタが無ければ、読み込み中のグラフを待たずに応答する。HostはSidecarの終了とプロジェクトの切り替えの前に送る                                                                                                                                                                                                                                                                                                                            |
| リグ                  | `openRig` は `RigProjection` で演奏中のリグを置き換える。リグと並び(デバイスIDと、VST3はパス、内蔵エフェクトは種別とモード)が同じならチェーンを使い回し、VST3のバイパスと内蔵エフェクトのパラメータ・バイパスだけを適用する。内蔵エフェクトのパラメータ照会・更新は `rig.effect.parameter.list`・`rig.effect.native.set` で行う。VST3のプラグイン状態は適用し直さない。並びやリグが変わるときは `closeRigEditor` でエディタの最終状態を取り込み、`closeRig` はエディタを閉じて状態を取り直して停止する(設計は audio-engine.md「リグ」) |
| 試聴                  | `openPluginAudition` は検証済みVST3をProjectの外で読み込みエディタを開く(設計は audio-engine.md「試聴」)                                                                                                                                                                                                                                                                                                                                                                                                                               |
| 投影                  | `prepareTimelineSnapshot` は `TimelineSnapshot` を受け取り、契約違反を `kind: timelineContract` として準備処理へ進めない(入れ替えの設計は audio-engine.md「グラフの入れ替え」)。実行できないオートメーションレーンは `AudioStatus.diagnostics.automationWarnings` へ返る(形式は audio-engine.md「オートメーション」)                                                                                                                                                                                                                   |
| Sidechainのグラフ投影 | `ExecutionGraph.mixer.sidechainSends` は正準と同じSource Track ID・Target Device ID・Level・Position・Enabledを持ち、未設定時も空配列を送る。LevelのLaneは `sidechainSendId` で接続を参照する。Realtime・Offline共通契約で、形状は `contracts/execution-graph/` の共有フィクスチャで検証する                                                                                                                                                                                                                                           |

MIDI系の意味づけは次の通りである。

| 命令                               | 意味                                                                                                                                                                                                                               |
| ---------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `setLiveMidiTarget`                | ライブ演奏の対象(Computer Keyboardが有効な間、またはPlay Surfaceを表示中のFocused Instrument Track)をRuntime-only状態に設定する。`trackId: null` で解除する。対象トラックは同一Track Runtimeを使い、トラック間補償遅延のみ迂回する |
| `sendTrackMidi` / `panicTrackMidi` | 要求内のTrack IDへライブMIDIを直接送る                                                                                                                                                                                             |
| `setFeedbackProtection`            | フィードバック保護の切替。解除は `active: false` で行う                                                                                                                                                                            |

### 4.5 エラー

`error` と `fault` は共通の形(`kind`、`message`、`operation`、`details`)を持つ。`kind` は分類、`operation` は失敗した操作、`details` は機械可読の追加情報である。

| `kind`             | 意味                                                                                                                                                                            |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `invalidCommand`   | `requestId` は読めたが命令をデコードできない                                                                                                                                    |
| `protocol`         | `requestId` も読めない行を受けた(`fault` で通知)                                                                                                                                |
| `noResponse`       | 命令の処理が応答せずに終わった                                                                                                                                                  |
| `timelineBusy`     | Graphのprepare・commit・discard、投影の置換、またはプラグイン試聴の初期化中で受け付けられない。Track Device命令も処理中の排他操作が終わるまで拒否し、Rustは再試行可能として扱う |
| `timelineContract` | `TimelineSnapshot` の契約違反                                                                                                                                                   |
| その他             | 各領域の失敗(`deviceLost`、`invalidAudioConfiguration` など)                                                                                                                    |

Rustは解釈できない行も捨てることなく扱う。`tracing` に記録し、`AudioStatus.diagnostics.protocolErrors` を加算し、行から `requestId` が読めればその要求を即座に失敗させる。プロセスは継続する。

### 4.6 録音と再生の応答

- `stopArrangeRecording` の応答は停止の受理を表し、適用前の `recording.active: true` を含むことがある。適用後の状態は `audioStatus` イベントで届く
- カウントイン中の停止は録音を取り消す。応答は `recording.cancelled: true` を持ち、確定処理は行わない
- 失敗時はRawあり → `recoverable`、Rawなし → `failed` へ必ず確定してから失敗を通知する。排他事項は audio-engine.md「録音の実行」を参照する
- 入力が欠損・不完全なTrackのマニフェストは `processedFile` を持たず、`record.list` の `processedUnavailableReason` で理由を確認できる。キャプチャ窓とRawのみテイクの扱いは audio-engine.md「録音の実行」を参照する
- Playの投影準備は非同期に行い、`transportStatus: starting` と `runtime-projection-status` で進捗を通知する
- デバイス切替のトランザクションと録音の実行の設計は audio-engine.md を参照する

### 4.7 イベントと出力レーン

C++の出力は3つのレーンに分かれる。`control` は順序を保つバリアで、書き込み時に滞留中の `telemetry` を捨てる。`state` はキーごとに最新の1件へ合流する。`telemetry` は損失を許す。

| type                                            | レーン      | 内容                                                                                                                                                    |
| ----------------------------------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ready`                                         | `control`   | 起動完了、プロトコル版、初期状態                                                                                                                        |
| `fault`                                         | `control`   | 要求に紐づかない構造化失敗(§4.5)                                                                                                                        |
| `recordingComplete`                             | `control`   | NativeのRaw / Processed / MIDI出力の確定結果。`directory`、`success`、失敗時の `message` を持つ                                                         |
| `audioStatus`                                   | `state`     | 状態・デバイス・録音・MIDI・Preview・ミュート理由・コールバック診断・内蔵エフェクトのゲインリダクション。Rustは `AudioStatus` へ写像して境界Bへ転送する |
| `pluginStateChanged` / `pluginParameterChanged` | `state`     | エディタ操作等によるプラグイン状態の変化。キーはデバイス(パラメータ変化はデバイスとパラメータ番号)                                                      |
| `rigPluginStateChanged` / `rigPluginStateFinal` | `state`     | リグのエディタ操作によるプラグイン状態の変化。キーはリグとデバイスで、`rigId` と `deviceId` を持つ                                                      |
| `audioMeters`                                   | `telemetry` | ピーク・リミッター診断・無効サンプル・フィードバック検知・Track Meter                                                                                   |
| `transportStatus`                               | `telemetry` | Transportの状態と再生位置、録音状態、適用済み命令番号、現役グラフのinstrument faults。投影診断は別イベントで通知する                                    |

`response` と `error` は `control` レーンを通る。

`transportStatus` は `state`(`stopped` / `starting` / `playing` / `paused` / `faulted`)、`revision`、`timelineTick`、`timelineSample`、`audioClockSample`、`sampleRate`、`appliedCommandSequence`、`recordingPhase`、`recordingStartTick`、`recordingPassOrdinal`、`armedTrackIds`、`instrumentFaults`、`clockGeneration`、`discontinuity` を持つ。Pause中は再生位置を保持し、Resume時にその位置から再開する。`timelineSample` は保留中のSeek先を含み、`revision` と `sampleRate` は現役グラフがない場合に `null` となる。`instrumentFaults` は現役グラフの同じ診断情報を `AudioStatus.diagnostics.instrumentFaults` と共有する。

`audioMeters` の `trackMeters` と `busMeters` はIDと左右Peak/RMS、Masterは左右の最終出力Peakを持つ。RustはRuntime投影の `projectId` を付けて `audio-meters` Host event(`AudioMeterFrame`)へ写像する。

診断値の窓の計算とトラック負荷の詳細はコードとテストを真実源とする。意味と用途は audio-engine.md「メーターと診断」を参照する。

`feedbackSuspected` は `FeedbackProtection` のミュート理由と連動する。ミュート理由と所有者ごとの解除規則は audio-engine.md「安全ミュート」を参照する。未解決クリップと欠落デバイスはNativeのTransport通知に含まれず、現役グラフの `ProjectionDiagnostics` として `RuntimeProjectionStatus.activeDiagnostics` から通知する。

---

## 5. 境界D: オフラインレンダリング(riffra-render)

Hostのrender.start / render.stems Jobはそれぞれ一つのriffra-renderを起動し、Realtimeと同じExecution Graphを渡す。GraphはMixerのMaster Effects・Bus・SendとTrackのoutputBusId、解決済みのプラグインパス・保存状態・接続先IDを含む。Nativeは必須フィールドと実行可能な参照を厳密に検証する。Graphの共有フィクスチャは contracts/execution-graph に置く。

| 項目 | 契約                                                                                                                                                                                                                                    |
| ---- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 起動 | RuntimeBinariesの実行ファイルを使用。配置規則はDesktopとHeadlessで共通                                                                                                                                                                  |
| 要求 | stdinへJSON 1行。renderTimelineOffline、protocolVersion: 5、requestにgraph、出力先、時間範囲、音声形式、レンダーモードと処理設定を含む。出力先は単一のMixdownまたはTrack IDと保存先の組のリスト                                         |
| 応答 | 成功はofflineRenderCompleteのframes・sampleRate、失敗はerror。contracts/sidecar/messages/render.*.jsonで形を固定                                                                                                                        |
| 異常 | Hostは要求の間stdinを開いたままにし、クローズでキャンセルを伝える。Nativeは途中出力を削除して終了し、猶予時間を超えて残るプロセスはHostが終了する。プロセス異常終了・応答不一致・デコード失敗はJob失敗として扱い、部分的なWAVを破棄する |

Hostが範囲・保存先・Asset登録・Manifestを管理し、Native workerはGraphの実行を担当する。`measurements` と `warnings` の意味、ステムとマスタリングの扱いは audio-engine.md「オフラインレンダリング」を参照する。

---

## 6. 境界E: デバイスプローブとプラグインスキャン

| 起動引数                                              | 応答                                     | 用途                                                         |
| ----------------------------------------------------- | ---------------------------------------- | ------------------------------------------------------------ |
| `riffra-audio --probe`                                | `{"type":"audioDeviceProbe", ...}` を1行 | ASIO/WASAPIのドライバ・デバイスの列挙専用                    |
| `riffra-audio --probe-channels <driver> <device> ...` | `{"type":"deviceChannels", ...}`         | 指定デバイスのチャンネル構成                                 |
| `riffra-plugin-scan <args>`                           | 型タグ付きJSON Lines                     | VST3の列挙・検証(スキャン結果は `ScanReport` としてジョブ化) |

- 直列化: 共有RuntimeのProbe Coordinator経由。待機と実行の双方にタイムアウトを適用する
- 失敗時: 「デバイス状態は変更されていない」ことを明示して失敗する。プローブ専用起動であり、実行中の `--serve` セッションとは独立する
- デバイスプローブの失敗は終了コードとstderrのメッセージで返す。スキャナは結果 `pluginScanResult`、ロード検証 `pluginLoadTestResult`、パラメータ記述 `pluginParameters`、サイドチェイン能力 `pluginSidechainCapability`、失敗 `pluginScanError` を型付きJSONで返す。エラーの `details.path` はパスまたは `null` を必ず持つ
- 出力はスキーマから生成したC++コーデックでエンコードし、`contracts/sidecar/messages/probe.*.json` と `pluginScan.*.json` で固定する。Rustは未知・欠落キーを拒否する型でデコードし、nullableのキーも省略を許さない
- 厳格性: スキャン結果はstdout全体を1件のJSONとしてパースし、単一に収まらない出力は候補を隔離して失敗とする。失敗メッセージにはstdout / stderrの抜粋を含める

---

## 7. 境界F: Local ClientとRiffra Host制御

実行モードと状態の所有は architecture.md「実行モード」を参照する。DesktopのHostConnectionManagerも同じControl Command(§2.2)とLocalHostClientを利用するため、EmbeddedとAttachedの制作操作は同じHost command境界を通る。CLIの一回実行と `--interactive` の各行も、送信前に `ControlCommand::decode` で型付きの命令になる。

Hostへ送る要求は、送信元（`person` / `agent`）を必ず持つ。Desktopは `person`、CLIとMCPは `agent` を送る。CLIの対話入力行には送信元を書かず、CLIが `agent` として送る。Hostは送信元と命令名を版の記録に残す。

Attached CLIの探索先はregistryのみである。

- 削除: プロセス不存在か別Host確定のときだけ登録を削除する。一時的な到達不能は一覧から外すだけで、登録は残る
- Helloでは接続の役割を明示する

```json
{"type":"hello","role":"command"}
{"type":"hello","role":"events"}
```

| 種類    | 用途                                                 |
| ------- | ---------------------------------------------------- |
| command | 要求と応答を運ぶ。Desktopは要求ごとに開く            |
| events  | `HostEventFrame { event, payload }` を運ぶ。長く保つ |

- Desktopは要求ごとにcommand接続を開く。長時間要求の実行中もTransport操作や緊急ミュートが並行して処理できる。応答には要求ごとのタイムアウトプロファイルを使い、通常は60秒、プラグイン状態のI/O（`plugin.state.set` / `plugin.state.patch`）は180秒とする
- イベント配信では、meterやtransport statusなど最新値で足りる通知を上書き集約する。重要通知は必ず配送し、待ち行列が溢れても接続を維持する
- 初期同期はイベント接続の確立後に `host.bootstrap` を取得する。一覧表示は軽量な `host.info` を使い、`host.bootstrap` は接続確定時のみ使う
- Host一覧はRegistryの探索に成功したHostを基準とし、個別の `host.info` 取得に失敗したHostを除外して、他のHostの表示を継続する。Registry探索自体の失敗は一覧全体のエラーとする
- 切替は新接続とbootstrapの準備後に現Hostを交換し、世代を更新して旧Host由来の遅延イベントを破棄する。切替は録音の完了後に行う。終了時はDisconnectedとなり、最終DataRootとinstanceIdを保持して再接続する。Project切替はHost切替と独立し、同一Host内のActive Projectだけを変更する

### 7.1 起動とフレーミング

ワンショットは階層化された引数で1つの操作を実行する。

```bash
riffra --data-root ./data session get
riffra --data-root ./data project list
riffra --data-root ./data project create --name "New Song"
riffra --data-root ./data project open <project-id>
riffra --data-root ./data track add --name Bass --kind instrument
riffra --data-root ./data serve --safe-mode
riffra --attach session get
riffra host list
riffra --attach --host <instance-id> session get
```

- Attachedは候補1件なら自動接続し、複数件なら `--host` によるinstanceId明示を要求する。`host list` はregistry表示だけのローカル操作である
- 対話モードは標準入力1行を1要求とし、標準出力へ1行応答をflushする。空行は読み飛ばす

```bash
riffra --data-root ./data --interactive
riffra --attach --interactive
```

- 要求は `command` と `params` を持ち、`requestId` は応答へそのまま返す。未知のエンベロープフィールドは `invalidRequest` として拒否する
- Project-bound requestには `expectedProjectId`(`project.list` / `host.bootstrap` で取得)を付ける。Live Hostは `expectedProjectId` を必須とし、欠落は `invalidRequest`、不一致は `conflict` で返す。Standaloneは自Active Projectで補完する

```json
{
  "requestId": "42",
  "command": "track.add",
  "expectedProjectId": "550e8400-e29b-41d4-a716-446655440000",
  "params": { "name": "Bass", "kind": "instrument" }
}
```

- AttachedではCLIがstdin各行をフレームへ変換して送る。Hostは1接続内を受信順に処理し、CLIは応答を1行ずつflushする。フレームは256 MiB以下のUTF-8 JSONとする。正準Sessionは不透明なPlugin Stateを丸ごと含むため、上限は実在のProjectではなく壊れた長さ表記を弾くための値である。応答がこれを超えた場合、Hostは接続を閉じずに `commandFailed` を返し、`sequence` には命令の結果の正準シーケンスを残す

### 7.2 応答とエラー

- 成功応答は対応する正準シーケンスを含む。`result.type` は命令ごとに表(§2.2)で決まる。`session.get` は `"session"`（曲の中身と作業状態）、正準状態の変更は `"arrangementMutation"`(`canonical` + `projection`、sequence一致)、その他は固有型を使う
- 結果とsequenceは同一 `CanonicalState` スナップショットから一貫して構築する

```json
{
  "requestId": "42",
  "ok": true,
  "sequence": 12,
  "result": { "type": "session", "value": {} }
}
```

| エラーコード         | 発生条件                                                                                       |
| -------------------- | ---------------------------------------------------------------------------------------------- |
| `invalidRequest`     | 入力形式、`params`、型、未知のコマンド、Project-bound requestの `expectedProjectId` 欠落が不正 |
| `commandFailed`      | Core、Host、保存処理が失敗                                                                     |
| `conflict`           | `expectedProjectId` が現在のactive Projectと不一致、または長期命令の実行中に正準状態が変化     |
| `hostUnavailable`    | Attached CLIがHostへ接続できない                                                               |
| `runtimeUnavailable` | Safe Mode中など、要求されたRuntimeを利用できない                                               |

機械判定はエラーコードで行い、message文字列の解析に頼らない。

```json
{
  "requestId": "42",
  "ok": false,
  "error": {
    "code": "conflict",
    "message": "active project changed",
    "details": { "expectedProjectId": "project:a", "currentProjectId": "project:b" }
  }
}
```

VST3ロードなど書き込み権を一時解放する長期命令では、実行中に正準状態が変化すると `conflict` で中止し、`details` に `expectedSequence` と `currentSequence` を返す。

履歴はProjectの保存先に残るため、`history.undo` / `history.redo` / `history.restore` はStandaloneのワンショットでも使える。serve / Attachedでは接続先Hostが開いているProjectの履歴を共有する。Mixerの一時プレビューはHostの現行sequenceを応答へ含めるが、Canonical sequence、履歴、保存は進まない。所有者と値の契約はサイドカー命令の節(§4.4)を参照する。

### 7.3 制作操作

CLIは入力形式だけを解釈し、制作規則と正準化は `riffra-core::Application` に委譲する。

Mixerの正準状態は `mixer.get`、Bus一覧は `mixer.bus.list`、Send一覧は `mixer.send.list` で取得する。結果のタグはそれぞれ `mixer`、`mixBuses`、`sends` である。Bus・Sendの追加、更新、削除とTrack主出力先の設定は通常の正準Mutationとして扱い、`arrangementMutation` を返す。`session.apply` にも含められ、作成したBusとSendのIDは `createdEntityIds` の `buses`・`sends` へ記録する。パラメーターの正本は `api/params/mixer.rs`、CLIの操作形式は `agents/skills/riffra-headless/SKILL.md` を参照する。

Sidechain接続は `mixer.sidechain.list` が `sidechainSends` を返す。`mixer.sidechain.add/update/remove` は同じ正準Mutation・Batch契約を使い、新しいIDは `createdEntityIds.sidechainSends` へ記録される。PreviewはRuntime操作であり、Batchには含まれない。

| 分類                   | コマンド                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Session / History      | `session inspect`、`session get`、`session settings update`、`history list`、`history restore`、`history undo`、`history redo`                                                                                                                                                                                                                                                                                                                                                       |
| Track / Routing        | `track list`、`add`、`update`、`remove`、`duplicate`、`reorder`、`audio-input`、`midi-input`                                                                                                                                                                                                                                                                                                                                                                                         |
| Audio Clip             | `clip audio list`、`add-asset`、`update`、`trim`、`split`、`duplicate`、`crossfade`                                                                                                                                                                                                                                                                                                                                                                                                  |
| MIDI Clip / Note       | `clip midi list`、`create`、`add-asset`、`update`、`trim`、`split`、`duplicate`、`clip midi note insert/update-many/remove-many/quantize/transform/duplicate`                                                                                                                                                                                                                                                                                                                        |
| Music Operations       | `music.midi-clip.create/resize`、`music.note.list/get/insert/update/remove`、`music.region.list`、`music.region.add`、`music.region.update`、`music.region.remove`、`music.harmony.resolve`、`music.harmony.list`、`music.harmony.insert`、`music.harmony.update`、`music.harmony.remove`、`music.harmony.realize`、`music.phrase.insert`                                                                                                                                            |
| Timeline / Arrangement | `clip remove`、`clip paste`、`music marker add/update/remove`、`music timebase update`、`transport loop set`、`record punch set`                                                                                                                                                                                                                                                                                                                                                     |
| Automation             | `automation get/list`(Canonical read)、`automation set`、`automation clear`                                                                                                                                                                                                                                                                                                                                                                                                          |
| Asset / Project        | `asset import-midi`、`asset preview`、`project list/create/open/delete/rename/export/import`                                                                                                                                                                                                                                                                                                                                                                                         |
| Instrument / Effect    | `plugin catalog list/realtime`、`instrument list/apply`、`instrument midi get/set`、`instrument vst3 set`、`plugin scan`、`instrument clear`、`effect add/remove/reorder`、`device bypass`、`device inspect`、`device parameter list/get/set`、`plugin preset list/get/set`、`plugin state save/load/import/inspect/read/patch`                                                                                                                                                      |
| Runtime services       | `audio status/diagnostics/probe/probe-channels`、`audio driver get/set`、`audio recover/startup-retry`、`record start/stop/status/list/rename/archive/promote/tag/delete/duplicates`、`render start/stems/list/export/delete`、`job get/cancel`、`asset search/update/related`、`analysis inspect/measure`、`missing list/relink/disable-plugin/replace-plugin`、`rig list/create/update/duplicate/delete`、`rig effect add/remove/move/update`、`rig start/stop`、`rig editor open` |

軽量投影の約束: `session inspect`、`track list`、`device inspect`、`music.note.*` は構造把握用であり、本文の取得は `session get`、`plugin.state.get` に委譲する。`device inspect` の応答範囲はmetadataとcapabilityである。

Agent向けCLIの正準Mutation応答は `mutation` receipt(sequence・投影状態・構造IDのみ)へ変換する。Desktop同期の共有プロトコルではCanonical結果を維持する。`plugin state save` は結果をファイルへ保存し、標準出力には保存先のみ返す。

Plugin Stateは不透明なデータとして運ぶ。JUCE製Pluginでは `plugin.state.inspect/read/patch` でValueTreeや埋め込みXMLを扱う。`patch` は全編集を1回で適用する。復元したState本体はPlugin内部の編集まで保持し、公開パラメータは適用後の値を保存する。

DesktopのTauri command境界とLive HostのControl Serverの機能分担は次の通りである。

| 操作群                                                               | Desktop / serve                   | Standalone                                                                           |
| -------------------------------------------------------------------- | --------------------------------- | ------------------------------------------------------------------------------------ |
| Runtime投影・トランスポート                                          | HostのRuntime                     | `runtimeUnavailable`                                                                 |
| 音声状態・Live MIDI                                                  | HostのAudio Runtime               | `runtimeUnavailable`                                                                 |
| Built-in一覧・プラグイン一覧・VST音源/エフェクト・デバイスパラメータ | HostのInstrument / Plugin Runtime | Built-inの一覧・割り当てはCanonical編集として利用可能、その他は `runtimeUnavailable` |
| 欠落依存                                                             | HostのMissing service             | `runtimeUnavailable`                                                                 |
| 録音                                                                 | HostのRecording                   | `runtimeUnavailable`                                                                 |
| レンダー・ジョブ                                                     | HostのRenderWorker                | `runtimeUnavailable`                                                                 |
| ライブラリ・解析・Asset preview                                      | Hostのshared service              | `runtimeUnavailable`                                                                 |

| 対象                | 契約                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 機能分担            | エディタ窓・ダイアログ・窓管理はDesktop shellに残り、open / 録音 / プレビュー / スキャン / ライブラリ・解析の実行はHost側を使う。エディタ由来の永続化はHost内の正準コミットで完結する                                                                                                                                                                                                                                                                                                                                                                    |
| Automation 読み取り | `automation.get`(0または1件のLane配列)・`automation.list`(任意 `owner` で絞り込み、省略時は全LaneをID順)・`automation.clear` は `target` を指定し、Canonical sequenceを変えない                                                                                                                                                                                                                                                                                                                                                                          |
| Automation 書き込み | `automation.set` は `target`、`interpolation`、`points` でLane全体を置き換える。Pointの `value` は数値、またはVST3 Device用の表示文字列で、表示文字列はLive Hostが数値へ変換して正準状態には数値のみ保存する（内蔵エフェクト対象は正規化数値のみを受け付ける）。`session.apply` も同じ契約で、変換・検証の失敗はBatch全体をコミットしない                                                                                                                                                                                                                |
| Render開始          | `render start`・`render.stems`・`render.remix` は接続先Hostの `RenderWorker` でJobを開始しIDを返す。部分指定は音楽座標 `start` / `end`、Scoreセクションの `section` / `occurrence`(1始まりの出現番号、保存済み `TimelineRegion` を範囲にする)、任意 `trackId`。Stemsは `allTracks` または `trackIds` と共有 `range`(不正IDは開始前に拒否)。`render.remix` は `renderId`（Stems Render）と、トラックごとの `gainDb`（ステムに含まれるゲインへの加算）・`pan` を受ける。任意の出力先を指定でき、出力先のフォルダがなければ作り、既存ファイルは上書きしない |
| Stems結果           | 全Stem生成後にだけJobへ設定される。共通開始・終了Tick、Sample Rate、フレーム数、各TrackのAsset ID・パスを含み、同じ内容を出力ディレクトリの `render.json` へ保存する。キャンセル・失敗が先に確定した場合は作成済みファイルとAsset登録を破棄する                                                                                                                                                                                                                                                                                                          |
| Render管理          | `render.export` は完了済みRenderを指定先へコピー(Stem・Captureは `render.json` もコピーし、出力先がなければ作る)、`render.list` / `render.delete` は管理対象の一覧と、ほかから参照されていないものだけの削除(外部Export済みファイルは残す)。`render.json` は所有ファイル(Asset ID・パス)と基本情報だけを根拠とし、測定形式が合わない `measurements` は空にして `diagnostics` で知らせる。状態照会と停止は `job get` / `job cancel`                                                                                                                       |
| 解析                | `analysis.inspect` は波形・RMS等を同期的に返し、`analysis.measure` は保存済みWAVの区間測定を非同期Jobで実行する(進捗・中止はJob契約)                                                                                                                                                                                                                                                                                                                                                                                                                     |
| Instrument MIDI     | `instrument.midi.get` はMIDI設定と現在のClip Noteへの警告を返し、`set` はBatch・Undo・Redoで扱える。演奏可能音域外でもMIDI 0〜127内のNoteは再生し、範囲外は送信しない                                                                                                                                                                                                                                                                                                                                                                                    |
| 同時実行制御        | 正準状態の書き込みはHostのProject書き込み権で直列化する。VST3ロードなど書き込み権を一時解放する長期命令は、準備時のsequenceとコミット時のsequenceを照合し、不一致を `conflict` で中止する。Project-bound要求は `expectedProjectId` でactive Projectを固定する                                                                                                                                                                                                                                                                                            |

---

## 8. 権限・ケイパビリティ(`src-tauri/capabilities/default.json`)

メインウィンドウは最小ケイパビリティで構成する。

| 権限                                         | 内容                     |
| -------------------------------------------- | ------------------------ |
| `core:default` / `core:window:allow-destroy` | コア操作とウィンドウ破棄 |
| `dialog:default`                             | ファイルダイアログ       |

更新フローはDesktop所有の `check_for_app_update` / `install_app_update` コマンドで提供する。`install_app_update` はEmbedded Hostを停止してからインストーラへ渡す。アプリの再起動はインストーラ側が行うため、プロセス再起動の権限は不要である。

---

## 9. NativeApi と境界の対応規則

`src/native/api/` はControl CommandとDesktop固有のTauri命令を、ドメイン用語のcapability interfaceへ写像する。命令名・引数名の知識はcapability層に集約し、各Featureは必要なcapabilityだけに依存する。低レベルAPIのimportはESLintで `src/native/` 配下に限定される。

- Host所有のmethodは `dispatchControl` 系でControl Commandを送る。命令名とParamsは生成された型で検査される。開始時と応答時のconnection generationが一致した応答だけが成功となり、bootstrap・Host切替・Reconnectは現在generationを更新する
- Window・dialog・Host selectorなどDesktop shell所有のmethodは通常の `invoke` を使う。再同期の対象はHost所有のmethodに限られる
- 制作状態を変更するmethodは `CanonicalState` を含む結果を返す。起動時の履歴可否はCoreのHistoryStateで判定する
- `previewChannelMix` と `previewMasterGainDb` はRuntime-onlyの一時プレビューであり、CanonicalStateを返すMutationではない。確定操作はそれぞれ `updateTrack` / `updateMixBus` と `setMasterGainDb` を使い、結果は正準状態と投影結果を含む `ArrangementMutationResult` を返す
- 状態を返す音声系methodは成功時に `AudioStatus` を返し、失敗時は `NativeCommandError` を投げる。MIDI送信系methodも失敗時は同じ例外を投げ、成功時に値を返さない。状態遷移と再試行はAudio設定Featureに集約する
- 失敗は `NativeCommandError` の `code` と `details` で分岐する。Nativeの `kind` / `operation` は `details` 内の `nativeAudio` 情報から参照する
