# Riffra Companion 設計書

PC の前にいなくても、手元のスマートフォンから Riffra の曲を聴き、直し、聴き比べられるようにする。Host を Web で公開する入り口（`riffra web`）と、そこから配信する小さな画面の操作面（Companion）、版を端末で聴くための音声ファイル（試聴ファイル）を定める。

## 1. 目的と範囲

| 項目   | 内容                                                                                                                                                                                                                  |
| ------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 目的   | 離れた場所で「聴く → 直す → 比べる → 戻す」を完結させる                                                                                                                                                               |
| 利用者 | Windows の Host を持つ本人。端末は Android の Chrome                                                                                                                                                                  |
| 範囲   | `riffra web`、試聴ファイルの準備と配信、Companion の画面、フロントエンドの Host 接続の抽象化、配布                                                                                                                    |
| 範囲外 | インターネットへの公開、VST3 のエディター画面の転送、スマートフォンからの録音・演奏、AI への指示の入力（エージェントは MCP から接続する）、オフライン動作、PC で鳴っている音の配信、PC の再生の操作、圧縮音声での配信 |

## 2. 名前

名前は「何のために作ったか」ではなく「それが何であるか」で付ける。`mobile`・`android`・`remote`・`phone` は、端末や距離という利用場面を指すだけで責務を表さないため、コード・コマンド・画面のどこにも使わない。

| 名前                             | 指すもの                                                       | この名前にする理由                                                                                                    |
| -------------------------------- | -------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------- |
| `riffra web`                     | 稼働中の Host を HTTP / WebSocket で公開するプロセス           | `riffra mcp`（Host を MCP で公開する）と同じ軸。公開に使う方式で名付け、誰が使うかを含めない                          |
| Companion                        | 聴く・直す・比べるに絞った操作面                               | Desktop の縮小版ではなく、Desktop と並んで使う別の操作面であることを表す                                              |
| `HostChannel`                    | フロントエンドから見た Host への通り道                         | `transport` は再生の操作（`transport.play`、`createTransportActions`）を指す語なので使わない                          |
| 試聴ファイル / `audition.render` | 1 つの版を、確定せずに聴くための音声ファイル。それを作る命令   | 版を確定せずに聴くことは既に `audition` と呼ぶ。`audition.start` は Host が鳴らし、`audition.render` は聴く側が鳴らす |
| workstation startup              | PC の機材を整える起動処理（プラグインの走査、MIDI の待ち受け） | 状態の写しを保つ処理と、PC の前の人のための処理を分ける                                                               |

## 3. 全体の構成

```mermaid
flowchart LR
    C["Companion<br/>Android Chrome"] <-->|"HTTPS / WSS"| TS["Tailscale Serve"]
    TS <-->|"HTTP / WS（127.0.0.1）"| WEB["riffra web"]
    WEB <-->|"Control 接続<br/>command / events"| HOST["riffra serve（Host）"]
    DESK["Desktop"] <-->|"Control 接続"| HOST
    HOST <-->|"JSON Lines"| ENGINE["riffra-engine"]
```

- `riffra web` は Host のクライアントであり、制作状態を持たない。落ちても曲と再生に影響しない
- 正準状態の変更は既存の Control Command だけで行う。Companion 専用の編集命令は作らない
- 送信元は `person` とする。履歴には、Desktop での人の変更と同じ区分で残る
- 通信の暗号化・証明書・利用者の確認は Tailscale Serve に任せ、`riffra web` は `127.0.0.1` だけで待ち受ける。待ち受けアドレスを変える引数は設けない

### 3.1 音の聴き方

`audition.render` が版を WAV に書き出し、端末の `<audio>` がそれを鳴らす。PC の音声デバイスも、PC で行っている再生も使わない。端末での再生の操作は Host へ送らず、通信の揺れに強く、位置を自由に動かせる。ミュートや音量の変更は、書き出し直して聴く。

### 3.2 Host の寿命

Desktop が起動した Host は、Desktop を閉じると終了する。Desktop を閉じた後も Companion を使うときは、`riffra serve` を先に起動しておき、Desktop はそこへ接続する。`riffra web` は Host を起動しない。

## 4. `riffra web`

### 4.1 コマンド

```text
riffra web --origin <URL> --allow-user <LOGIN>... [--port <PORT>] [--host <INSTANCE_ID>]
```

| 引数           | 必須 | 内容                                                                                                                                                                       |
| -------------- | ---- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--origin`     | 必須 | ブラウザから見た URL の origin（例: `https://studio.example.ts.net`）。`https` に限る。例外として `http://localhost[:port]` を許す（開発用）。パス・クエリがあれば拒否する |
| `--allow-user` | 必須 | 許す Tailscale のログイン名。複数回指定できる                                                                                                                              |
| `--port`       |      | 待ち受けるポート。既定は `4820`                                                                                                                                            |
| `--host`       |      | 既存の共通引数。Host の選び方は `riffra mcp` と同じ（1 つなら自動、複数なら指定必須）                                                                                      |

- `--attach`・`--data-root`・`--interactive` との併用は、`mcp` と同じ形の文言で拒否する
- 起動時に Host がなければ終了する。起動後に Host が入れ替わったときは、`HostSessionClient` の既存の規則（同じ DataRoot の Host へ追従）に従う
- 記録は標準エラー出力へ `tracing` で書く。ログイン名と要求の中身は書かない

### 4.2 要求の確認

すべての要求に、経路を問わず次の順で確認を行う。1 つでも外れたら `403` を返し、本文は `{"code":"forbidden","message":"request is not allowed","details":null}` とする。どの確認で外れたかは応答に書かず、`warn` で記録する。

| 確認                   | 対象                | 条件                                                                                           |
| ---------------------- | ------------------- | ---------------------------------------------------------------------------------------------- |
| `Host`                 | すべて              | `--origin` のホスト（ポートを含む）と一致する                                                  |
| `Origin`               | `POST` と WebSocket | `--origin` と一致する。ヘッダーがなければ拒否する                                              |
| `Tailscale-User-Login` | すべて              | `--allow-user` のいずれかと ASCII の大文字小文字を区別せず一致する。ヘッダーがなければ拒否する |

`Host` と `Origin` の確認は、PC や端末のブラウザで開いた無関係なページが `127.0.0.1` や DNS の付け替えを通じて要求を送ることを防ぐ。`Tailscale-User-Login` は Tailscale Serve が付け、外から来た同名のヘッダーを取り除く。タグ付きの端末からの要求には付かないため、拒否される。

応答には `Content-Security-Policy: default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:`、`X-Content-Type-Options: nosniff`、`Referrer-Policy: no-referrer` を付ける。

### 4.3 経路

| 経路                                | 内容                                                                                                    |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `GET /`、`GET /<file>`              | Companion の静的ファイル。`/` は `companion.html`。`/assets/` 以下は `immutable`、それ以外は `no-cache` |
| `POST /api/commands`                | Control Command を 1 件実行する（4.4）                                                                  |
| `GET /api/events`（WebSocket）      | Host の通知（4.5）                                                                                      |
| `GET /api/auditions/<job-id>/audio` | 試聴ファイル（4.6）                                                                                     |

### 4.4 命令の実行

要求の本文は `{"command": string, "params": object, "expectedProjectId": string | null}`。上限は 1 MiB。

1. `ControlCommand::decode` で解く
2. `is_exposed(&ControlCommand) -> bool` が偽なら `403`（4.2 と同じ本文）
3. Project に属する命令で `expectedProjectId` がなければ `400` / `invalidRequest`。Host の今の Project で補わない。端末が見ている曲と違う曲を編集することを防ぐ。Host に属する命令では `expectedProjectId` を無視する
4. `spawn_blocking` で `HostSessionClient` へ送る

| 結果                                    | 状態  | 本文            |
| --------------------------------------- | ----- | --------------- |
| 成功                                    | `200` | 命令の結果の値  |
| `invalidRequest`                        | `400` | `ProtocolError` |
| `conflict`                              | `409` | `ProtocolError` |
| `commandFailed`                         | `422` | `ProtocolError` |
| `hostUnavailable`・`runtimeUnavailable` | `503` | `ProtocolError` |

`is_exposed` が真を返す命令は次だけとする。ファイルのパスを受け取る命令、PC の再生と機材を動かす命令、Host を止める命令は含めない。`audio.status` と `audio.projection.get` は、共用する `session` が接続時に読むために含める。

| 用途     | 命令                                                                                                          |
| -------- | ------------------------------------------------------------------------------------------------------------- |
| 初期状態 | `host.bootstrap`、`audio.status`、`audio.projection.get`                                                      |
| Project  | `project.list`、`project.open`                                                                                |
| ミックス | `track.update`、`mixer.bus.update`、`audio.master-gain.set`                                                   |
| 音色     | `library.instrument.list`、`instrument.apply`、`plugin.preset.list`、`plugin.preset.get`、`plugin.preset.set` |
| 版       | `history.list`、`history.diff`、`history.undo`、`history.redo`、`history.restore`、`audition.render`          |
| ジョブ   | `job.get`、`job.cancel`                                                                                       |

列挙は `matches!` で書く。新しい命令は、ここへ足すまで公開されない。

ドラッグ中の一時値（`mixer.channel.preview` など）は公開しない。一時値は確定か復元の命令が届くまで現役グラフに残るため、通信が切れると、PC で確定値と違う音が鳴り続ける。Companion の音量は、指を離したときの確定だけを送る。

### 4.5 通知

接続ごとに Host の `events` 接続を 1 本開き、`HostEventFrame` の JSON をそのままテキストで送る。`audio-meters` と `transport-status` は、高い頻度で届き、Companion が使わないため送らない。

- WebSocket が開いていることは、Host とつながっていることを意味する。Host の接続を開いてから WebSocket の昇格に応じ、開けなければ `503` を返す
- Host の接続が切れたら、WebSocket をコード `1012` で閉じる
- 受け渡しは容量 64 の `tokio::sync::mpsc` で行い、いっぱいになったら読み取りスレッドが待つ。詰まりは Host の既存のキューへ伝わり、追いつけない接続の切断がそのまま働く
- 5 秒ごとに ping を送り、10 秒のあいだ何も届かなければ閉じる

### 4.6 試聴ファイルの配信

1. `job.get` で `<job-id>` を引く
2. 種類が `Audition`、状態が `completed`、結果のパスがあるとき、そのファイルを `tower_http::services::ServeFile` で返す。`Range` 要求は `ServeFile` が処理する
3. 当てはまらないとき、またはファイルが消えているときは `404`

返すファイルのパスは必ず Host の応答から得る。要求からパスを受け取らない。応答には `Cache-Control: private, no-store` を付ける。

### 4.7 終了

`Ctrl+C` で、新しい接続の受け付けを止め、開いている WebSocket を閉じ、Host への読み取り（4.8）を止めてから終わる。

### 4.8 Host への接続の共通部品

`riffra-control` に、Host の通知を読み取るスレッドの寿命を持つ型を置く。

```rust
/// A thread that reads one Host event stream until it ends or this value is dropped.
pub struct HostEventReader { /* stop flag, close handle, join handle */ }

impl HostEventReader {
    pub fn spawn(
        name: &str,
        stream: LocalHostEventStream,
        on_event: impl FnMut(Result<HostEventFrame, LocalHostClientError>) -> ControlFlow<()> + Send + 'static,
    ) -> Result<Self, LocalHostClientError>;
}
```

- `Drop` は、今の `AttachedEventStream::halt`（Desktop の `host_connection.rs`）の手順をそのまま移す。`AttachedEventStream` は消し、Desktop もこの型を使う

`riffra-api` の `HostSessionClient` は次のように変える。

- `connect` と `from_discovery` が `origin: RequestOrigin` を受け取り、`dispatch_with_project_binding` と `active_project_id` が使う。CLI と MCP は `Agent`、`riffra web` は `Person` を渡す。引数を取れない `impl From<LocalHostDiscovery>` は消す
- `open_event_stream()` を足す。Host が終了していたときの追従は `send` と同じにする

### 4.9 依存と配置

`apps/cli/Cargo.toml` に `axum`（`0.8`、機能 `ws`）と `tower-http`（`0.7`、機能 `fs`・`set-header`）を足し、`tokio` に `net`・`signal` を足す。

```text
apps/cli/src/web/
├─ mod.rs        # run、経路の組み立て、終了
├─ guard.rs      # 4.2
├─ commands.rs   # 4.4 と is_exposed
├─ events.rs     # 4.5
└─ audition.rs   # 4.6
```

## 5. 試聴ファイル

### 5.1 命令

```text
AuditionRender = "audition.render" (AuditionRenderParams) -> Job, project;
```

```rust
/// Selects the revision written to an audition file.
pub struct AuditionRenderParams {
    pub revision: RevisionRef,
}
```

- 選んだ版の曲の全体を、今の作業状態（ミュート・ソロ・書き出しの条件）で WAV にする。再生・ループ範囲・動いている試聴（`audition.start`）には触れない
- `BackgroundJobStatus::Audition` を返す。結果は作ったファイルのパス
- 今の版も指定できる
- Safe Mode と録音中でも受け付ける。`render.start` と同じく、音声デバイスを使わない
- 同じファイルが既にあれば、ジョブを作って直ちに `completed` にする。同じファイルを作っているジョブがあれば、新しく始めずにそのジョブを返す

CLI は `riffra --attach audition render --revision <ref>` を持つ。`render start` と同じくジョブの完了まで待つ。MCP には足さない。

### 5.2 実装

- `host/audition.rs` の `start_audition` から、版の番号と曲の中身を得る部分を `audition_revision(&RevisionRef, &ProjectWriter) -> Result<(RevisionNumber, Arc<CreativeSession>), ProtocolError>` に切り出し、2 つの命令で使う
- `render/audition.rs` の範囲を次の型にする。`audition.start` は `Range`、`audition.render` は `EntireArrangement` を使う

```rust
/// The part of a revision an audition file holds.
pub(crate) enum AuditionExtent {
    Range(TickRange),
    EntireArrangement,
}
```

| 項目           | `Range`                         | `EntireArrangement`                                             |
| -------------- | ------------------------------- | --------------------------------------------------------------- |
| 範囲           | 指定のとおり                    | `resolve_range(session, work, &RenderRange::EntireArrangement)` |
| 終点のイベント | 含めない                        | 含める（`include_end_events: true`）                            |
| ファイル名     | `<版>-<始点>-<終点>-<hash>.wav` | `<版>-entire-<hash>.wav`                                        |

- 余韻は、どちらも作業状態の `render.tail_seconds` を付ける
- `HostState` に `audition_renders: Mutex<HashMap<PathBuf, String>>`（作成中のファイルとジョブ ID）を持つ。登録はジョブを始める前に行い、解除はジョブの終わりに `Drop` で行う
- 置き場所、1 Project あたり 8 ファイルの上限、消す時期は、`audition.start` の書き出しと共用する

WAV は書き出しのまま（32-bit float）配る。48 kHz ステレオで約 3 Mbps であり、音を変えない。

## 6. フロントエンドの Host 接続

### 6.1 `HostChannel`

`native/channel/host-channel.ts` に置く。Host との通り道が満たす約束を表し、Tauri の命令名を外へ出さない。

```ts
/** One way of reaching a Host: through the Desktop shell, or through `riffra web`. */
export interface HostChannel {
  dispatch(command: ControlCommand): Promise<unknown>;
  bootstrap(): Promise<BootstrapState>;
  connectionState(): Promise<HostConnectionState>;
  reconnect(): Promise<HostConnectionBootstrap>;
  importMidiBytes(name: string, bytes: number[]): Promise<AssetId>;
  listen<T>(event: string, callback: (payload: T) => void): Promise<() => void>;
}
```

| 実装               | 置き場所                          | 内容                                       |
| ------------------ | --------------------------------- | ------------------------------------------ |
| `tauriHostChannel` | `native/channel/tauri-channel.ts` | 今の `invoke` と `listen` の呼び出しを移す |
| `WebHostChannel`   | `native/channel/web-channel.ts`   | `fetch` と WebSocket。6.2                  |

- `HostBridge` は `constructor(channel: HostChannel)` とし、`invokeHost(command, args)` を `run<T>(operation: (channel: HostChannel) => Promise<T>)` に置き換える。世代の確認と、連続操作の合流は今のまま持つ。合流のキューは引数ではなく `ControlCommand` を持つ
- `eventApi` は `createEventApi(bridge)` に変え、`bootstrap.ts`・`host-connection.ts`・`events.ts` から `@tauri-apps` の import をなくす
- `updater.ts` は Desktop シェル自身の更新であり Host の機能ではないので、`tauri-channel.ts` が公開する `invokeTauri` を直接使う
- `native/invoke.ts` の `invoke` は消す。エラー型・`HostBridge`・`logNativeError`・`isNativeRuntime` は残す
- `createNativeApi(bridge)` の既定引数をなくす。`native/api/index.ts` は `new HostBridge(tauriHostChannel)` を渡す

どの実装を使うかは、実行時の判定ではなく入り口のファイル（Desktop の `main.tsx`、Companion の `companion/main.tsx`）が決める。

### 6.2 `WebHostChannel`

| 操作              | 動作                                                                                                                                  |
| ----------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| `dispatch`        | `POST /api/commands`。`expectedProjectId` には、この端末に最後に届けた Project の ID を入れる                                         |
| `bootstrap`       | `host.bootstrap` を実行し、`BootstrapState` に直す。`nativeAvailable` は `true`、`vst3Root` は空文字、`hostConnection` は今の接続状態 |
| `connectionState` | 手元の接続状態を返す。`mode` は `attached` か `disconnected`、`dataRoot`・`instanceId`・`pid` は `null`                               |
| `reconnect`       | 待ち時間を飛ばして直ちにつなぐ                                                                                                        |
| `importMidiBytes` | `NativeCommandError`（`code: 'unsupported'`）で拒否する                                                                               |
| `listen`          | 通知の名前ごとに登録する。`host-connection-changed` はこのクラスが自分で出す                                                          |

接続の手順は次のとおり。

1. `/api/events` を開く。届いた通知はためておく
2. `bootstrap` を取る
3. `generation` を 1 進め、`host-connection-changed`（`attached`、`bootstrap` 付き）を出す
4. ためた通知を順に流し、以後はそのまま流す

- 手順は試行ごとの番号で確かめ、古い試行の応答を捨てる
- 切れたら `host-connection-changed`（`disconnected`）を出し、1・2・4・8・10 秒の間隔でつなぎ直す。以後は 10 秒ごと
- `visibilitychange` で画面に戻ったとき、または `online` が来たとき、切れていれば直ちにつなぐ
- 切れているあいだの差分は追わない。つなぎ直すたびに全体を取り直す
- `state-resync-required` を受けたら、接続を閉じて手順をやり直す
- Project の ID は、`bootstrap` と `project-activated` を届けた時点で更新する

`fetch` の失敗は `hostUnavailable`、本文のあるエラーは本文の `code` を持つ `NativeCommandError` にする。

### 6.3 起動処理の分離

`session/runtime.ts` の `bindSessionRuntime` は、状態の写しを保つ処理と、PC の機材を整える処理を兼ねている。Companion を開いただけでプラグインの走査や MIDI の待ち受けが始まらないよう、2 つに分ける。

| 関数                     | 呼ぶ側               | 内容                                                                                                                   |
| ------------------------ | -------------------- | ---------------------------------------------------------------------------------------------------------------------- |
| `bindSessionRuntime`     | Desktop と Companion | 通知の購読、`bootstrap`、再生位置、投影の状態、最初の `getAudioStatus`                                                 |
| `bindWorkstationStartup` | Desktop だけ         | 録音の一覧、デバイスの探索、`enableMidi`、リグの読み込み、`tryStartupRestore`。`session/workstation-startup.ts` に置く |

Desktop の `AppShell` は `useSessionRuntime()` と `useWorkstationStartup()` の両方を呼ぶ。

### 6.4 試聴ファイルの用意

- `AuditionApi` に `renderAudition(params: AuditionRenderParams)` を足す
- `session/commands/jobs.ts` の `finished` を `waitForJob(store, jobId, hostScope, signal?)` として切り出し、`createJobRunner` と下の処理で使う
- `session/commands/audition-files.ts` に `createAuditionFileActions` を置き、`actions.auditionFiles` として公開する。`render(revision, signal)` は `audition.render` を実行し、終わったらジョブ ID を、取り消し・切断なら `null` を返す。失敗は `notify` で示す
- 書き出しの途中で切れたら、つなぎ直した後に同じ要求を送る。Host は作成中のジョブか、できているファイルを返すので、二重には書き出さない
- `native/channel/web-channel.ts` が `auditionAudioUrl(jobId)` を公開し、経路の文字列をここだけに置く

### 6.5 層

`apps/desktop/src/companion/` を、`app` と並ぶ最上位の層として足す。

- `companion` は `session`・`native`・`model`・`shared`・`styles` に依存し、`app` と `features` には依存しない。他の層は `companion` に依存しない。`eslint.config.js` の `LAYER_FORBIDDEN_IMPORTS` と `desktopLayerConfig` で強制する
- `features/history/model/change-label.ts` は画面に依存しない変換であり、2 つの画面から使うので `model/change-label.ts` へ移す。テストも `test/model/` へ移す
- Desktop の画面部品は流用しない。寸法も操作も違うため、共有は `session` 以下で行う

## 7. Companion の画面

縦持ちを前提とし、文言は Desktop と同じく英語にする。触れる部品は 44 px 以上とする。色・文字・余白は `styles/tokens.css` を直接参照し、Companion 専用の色は作らない。

```text
┌──────────────────────────┐
│ Project 名 ▾      ● 接続 │  上部
├──────────────────────────┤
│                          │
│  Listen / Mix / Versions │  画面
│                          │
├──────────────────────────┤
│ ▶  1:24 ───●──── 3:40    │  端末での再生（全画面で共通）
├──────────────────────────┤
│ Listen    Mix   Versions │  切り替え
└──────────────────────────┘
```

### 7.1 上部と共通の表示

- Project 名を押すと一覧が開き、選ぶと `project.open` を実行する。Desktop の表示も切り替わるため、一覧の上部に `Opens on the computer too` と示す
- 切断中は上部に `Reconnecting…` を出し、編集の操作を無効にする。読み込み済みの試聴ファイルは鳴らし続ける
- 失敗は既存の `notify` と `ToastStack` で示す
- 再生バーのすぐ上に、書き出しを待つあいだは `Rendering…` と `Cancel` を出す。どの画面にいても同じ場所に出す
- 今の版のファイルを持っていて、正準状態の `sequence` が書き出しを頼んだときと違っていたら、同じ場所に `Update` を出す。押すと再び `audition.render` を実行する。音が変わらない変更ならファイルが既にあるので、すぐ終わる

### 7.2 Listen

- 版を 2 つ（`A` と `B`）選べる。初期値は `A` が今の版、`B` はなし。「今の版」は番号に固定せず、変更を重ねても常に最新の版を指す
- 再生を押したとき、選んだ版の `audition.render` を実行し、終わったら鳴らす。画面を開いただけでは書き出さない
- `B` を選ぶと `A` / `B` の切り替えが出る。切り替えは、2 つの `<audio>` を同じ秒数にそろえて行う。長さを超えるときは終わりにそろえる。再生中に、まだ書き出していない側へ切り替えたときは、直ちに書き出して同じ位置から鳴らす
- `404` が返ったら、`audition.render` から 1 回だけやり直す
- Media Session に曲名・版・再生・停止・シークを登録し、ロック画面から操作できるようにする

再生は `companion/audition-player.ts` に閉じる。このモジュールは音声の URL を受け取って鳴らし、再生・位置・長さ・失敗を知らせるだけで、`HostChannel`・`session`・版を知らない。命令の送信や状態の同期から切り離しておくことで、音の届け方を変えてもこれらに影響しない。

### 7.3 Mix

- トラック、バス、マスターの順に並べる。各行に名前、ミュート、ソロ、音量を置く。マスターは音量だけとする
- 音量は `useChannelMixValue` と `useMasterGainValue` を使う。両方の `options` に `preview?: boolean`（既定は `true`）を足し、Companion は `false` を渡す
- 楽器トラックの名前を押すと、音色の画面（`SoundSheet`）を開く

| 音源 | `SoundSheet` の内容                                                                       |
| ---- | ----------------------------------------------------------------------------------------- |
| VST3 | `plugin.preset.list` の一覧。今のプリセットに印を付け、選ぶと `plugin.preset.set`         |
| 内蔵 | `library.instrument.list` のうち、今の音源と同じカテゴリの一覧。選ぶと `instrument.apply` |

一覧が空なら `No presets` と示す。

### 7.4 Versions

- `resolveHistorySelection` の行を新しい順に並べ、送信元（人・エージェント・Score）と時刻を示す
- 行を開くと、`model/change-label.ts` の文言で変更点を示す
- `Compare` は、`A` をその変更の直前の版、`B` をその版にして Listen へ移る
- `Restore` は `history.restore` を実行する。`Undo` と `Redo` は画面の上部に置く

## 8. ビルドと配布

- `apps/desktop/companion.html` と `apps/desktop/vite.companion.config.ts` を足す。入り口は `src/companion/main.tsx`、出力は `apps/desktop/build/companion/`。`dist/` は Tauri が Desktop 本体へ埋め込むため、そこへは出さない。`eslint.config.js` の `ignores` に `apps/desktop/build` を、`tsconfig.node.json` の `include` に設定ファイルを、`knip.json` の `entry` に入り口を足す
- `apps/desktop/package.json` に `build:companion`（`vite build --config vite.companion.config.ts`）を足し、`build` は `npm run typecheck && vite build && npm run build:companion` とする
- `apps/desktop/public-companion/` に `manifest.webmanifest`（`name` と `short_name` は `Riffra`、`display` は `standalone`、`start_url` は `/`）と、192 px・512 px のアイコンを置く。Vite の `publicDir` に指定する
- Service Worker は置かない。オフラインで使えるものがなく、古い画面が残る原因になる
- `scripts/dev/ensure-desktop.mjs` に `stageCompanionResources()` を足し、`build:companion` を実行して `src-tauri/resources/companion/` へ置く。`tauri.conf.json` の `resources` に `"resources/companion": "riffra-resources/companion"` を足す
- `apps/cli/src/resources.rs` に `companion_root()` を足す。開発時の指定は `RIFFRA_COMPANION_ROOT`
- 開発では `vite --config vite.companion.config.ts`（ポート `1430`）を使い、`/api` を `127.0.0.1:4820` へ転送する。転送時に `Host` を `localhost:1430`、`Tailscale-User-Login` を環境変数 `RIFFRA_WEB_USER` の値にする

## 9. 使い始めるまで

```text
riffra --data-root <path> serve
riffra web --origin https://<machine>.<tailnet>.ts.net --allow-user <login>
tailscale serve --bg --https=443 http://127.0.0.1:4820
```

端末では Tailscale に接続し、Chrome で `--origin` の URL を開いてホーム画面に追加する。

- Tailscale の HTTPS を有効にすると、端末の完全なホスト名が証明書の公開記録に載る。知られて困る名前を付けない
- PC がスリープすると使えない
- `riffra web` が動いているあいだは、Desktop の更新が拒否される。更新の前に止める

## 10. 変わらない性質

- 正準状態を変える経路は Control Command だけである。`riffra web` は状態を持たず、Companion は写しを持つ
- `riffra web` は `127.0.0.1` 以外で待ち受けない。4.2 の確認を通らない要求は、静的ファイルも含めて応えない
- 端末が見ている Project と違う Project への編集は `conflict` になる
- 端末や通信の遅さが、音声の処理と、他のクライアントへの通知を待たせることはない
- Project を切り替えない限り、Companion の操作で PC の再生・再生位置・ループ範囲は動かない。編集の結果が PC の再生に反映されるのは、Desktop で編集したときと同じである
- 試聴ファイルは、書き出しの履歴にも素材にも現れない

## 11. テスト

| 置き場所                                 | 観点                                                                                                                                          |
| ---------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------- |
| `apps/cli/src/web/guard.rs`              | `Host`・`Origin`・ログイン名のそれぞれが欠けた要求と違う要求を拒否する。静的ファイルも対象になる                                              |
| `apps/cli/src/web/commands.rs`           | `host.shutdown`・`render.start`・`transport.play` を拒否する。Project に属する命令で ID がなければ拒否する。エラーコードと状態の対応          |
| `apps/cli/src/web/audition.rs`           | 完了した試聴のジョブだけがファイルを返し、`Range` に応じる。他の種類のジョブと、消えたファイルは `404`                                        |
| `apps/cli/tests/web_gateway.rs`          | Safe Mode の Host と実プロセスで、`bootstrap`、`track.update` の確定と `canonical-state-changed` の到着、Host の終了で WebSocket が閉じること |
| `riffra-control` の `client.rs`          | `HostEventReader` の破棄が、読み取り待ちのスレッドを終わらせる                                                                                |
| `riffra-runtime` の `host/audition.rs`   | `audition.render` が再生・ループ範囲・動いている試聴を変えない。作成中の同じファイルを求めると同じジョブが返る                                |
| `riffra-runtime` の `render/audition.rs` | 全体と、同じ始点と終点の範囲とで、ファイル名が分かれる                                                                                        |
| `src/test/native/web-channel.test.ts`    | `bootstrap` より前に届いた通知が後から順に流れる。つなぎ直しで世代が進み、古い応答を捨てる。Project を切り替えた後の命令が新しい ID を持つ    |
| `src/test/session/runtime.test.ts`       | `bindSessionRuntime` だけでは、走査・MIDI・デバイスの探索が呼ばれない                                                                         |
| `src/test/companion/`                    | `Update` が出る条件。`404` の後のやり直しが 1 回で止まる。`A` / `B` の切り替えで再生位置が保たれる。音量のドラッグ中に命令を送らない          |

自動では確かめられないものは、Android の実機と Tailscale で確かめる。

| 確かめること                      | 合格の条件                               |
| --------------------------------- | ---------------------------------------- |
| 画面を消して 10 分聴く            | 止まらず、ロック画面から操作できる       |
| `riffra web` を止めて再び起動する | 操作なしでつながり直し、最新の状態を示す |
| モバイル回線で聴く                | 再生中に止まらない                       |

## 12. ドキュメント

永続するドキュメントには、この設計書の型・数値・手順を写さず、仕組みの考え方と、使う人に見える振る舞いだけを書く。既存の章の流れに組み込み、追記の形にしない。

| 文書                                     | 書く内容                                                                                             |
| ---------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `docs/architecture.md`                   | プロセス構成に `riffra web` を加える。フロントエンドの構造に `companion` 層と `HostChannel` を加える |
| `docs/ipc.md`                            | `riffra web` の境界を 1 章設ける（公開する範囲の考え方、確認、配信）                                 |
| `docs/audio-engine.md`                   | 版の試聴に試聴ファイルを加える                                                                       |
| `docs/ui-ux.md`                          | Companion の章を設ける                                                                               |
| `README.md`                              | 使い方の表に Companion を加え、9 章の手順を載せる                                                    |
| `AGENTS.md`                              | リポジトリの地図の層の説明に `companion` を加える                                                    |
| `agents/skills/riffra-headless/SKILL.md` | `audition render`                                                                                    |

## 13. 消すもの

次の名前が、定義も参照も残っていないことを検索で確かめる。

- `AttachedEventStream`（4.8）
- `HostBridge.invokeHost`、`native/invoke.ts` の `invoke`、`eventApi`（6.1）
- `features/history/model/change-label`（6.5）
- `impl From<LocalHostDiscovery> for HostSessionClient`（4.8）

`@tauri-apps` の import が、`native/channel/tauri-channel.ts` と `native/dialog.ts` 以外にないことも確かめる。

## 14. コミットの分け方

1. `refactor(control): own host event readers in one type`（4.8）
2. `refactor(desktop): reach the host through a channel`（6.1、6.3、6.5）
3. `feat(runtime): render auditions to files`（5 章）
4. `feat(cli): expose a running host over the web`（4 章）
5. `feat(companion): listen, mix, and compare from a small screen`（6.2、6.4、7 章、8 章）
6. `docs: describe the companion and the web gateway`（12 章）
