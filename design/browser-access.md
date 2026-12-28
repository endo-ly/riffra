# Browser access: Desktop からブラウザ公開を操作する

スマートフォンや別の PC のブラウザから曲を開く機能を、Desktop の画面だけで始め、使い、止められるようにする。コマンド入力、URL の組み立て、ログイン名の確認を不要にし、ウィンドウを閉じた後もブラウザからの利用を続けられるようにする。

## 1. 利用者から見た動作

### 1.1 規則

利用者が覚えることは 1 つだけにする。

> **Browser access がオンの間はブラウザから使える。オフなら使えない。**

- オンのままウィンドウを閉じると、画面だけが終わり、トレイアイコンが残る。ブラウザからの利用は途切れない。
- オフでウィンドウを閉じると、すべて終わる。トレイアイコンは出ない。
- Riffra や PC を起動しただけではオンにならない。例外はアップデートによる再起動だけで、直前の状態に戻す(6 章)。

### 1.2 状態

| 状態           | Desktop 本体 | ウィンドウ | Host・音声エンジン | web | トレイ |
| -------------- | ------------ | ---------- | ------------------ | --- | ------ |
| 通常           | ○            | ○          | ○                  | −   | −      |
| 公開中         | ○            | ○          | ○                  | ○   | −      |
| トレイで公開中 | ○            | −          | ○                  | ○   | ○      |
| 終了           | −            | −          | −                  | −   | −      |

```mermaid
stateDiagram-v2
    [*] --> 通常: 起動
    通常 --> 公開中: スイッチをオン
    公開中 --> 通常: スイッチをオフ
    通常 --> 終了: ウィンドウを閉じる
    公開中 --> トレイで公開中: ウィンドウを閉じる
    トレイで公開中 --> 公開中: Open Riffra / Riffra を再度起動
    トレイで公開中 --> 終了: Stop browser access and quit
    終了 --> [*]
```

表の Host は Desktop が起動したものを指す。CLI の `riffra serve` で起動した Host へ接続しているときは、Desktop が終了しても Host は残り、web だけが止まる。

### 1.3 対象と前提

| 項目           | 決定                                                                                  |
| -------------- | ------------------------------------------------------------------------------------- |
| 公開の経路     | Tailscale Serve だけ。tailnet の外(Funnel)には公開しない                              |
| 公開する URL   | `https://<この PC の MagicDNS 名>:8447`                                               |
| 公開ポート     | `8447` 固定。設定項目も、別の番号への自動切替も設けない                               |
| web の待ち受け | `127.0.0.1:4820` 固定                                                                 |
| 使える人       | この PC で Tailscale にログインしている利用者だけ                                     |
| CLI の位置づけ | `riffra web` は画面のない PC で使う手段として残す。CLI で起動した web は CLI で止める |

## 2. 画面

### 2.1 配置

左上の Project / Host パネルの、Host の欄に置く。公開する対象は Host であり、PC の音声機材を扱う Audio Settings には置かない。

```text
┌ Project and Host ───────────────┐
│ (Project の欄)                   │
├─────────────────────────────────┤
│ HOST                 Reconnect  │
│ ● Riffra                        │
│ PID 8348 · D:\Music\Riffra      │
│                                 │
│ Browser access           [ ON ] │
│ https://….ts.net:8447    [Copy] │
│ ┌──────┐                        │
│ │  QR  │ Signed in as <login>   │
│ └──────┘                        │
│ Keeps running in the tray after │
│ you close the window.           │
└─────────────────────────────────┘
```

ブラウザで開いた画面(`atComputer` が偽)には、行ごと出さない。

### 2.2 状態ごとの表示

| 状態       | スイッチ   | スイッチの下                                            |
| ---------- | ---------- | ------------------------------------------------------- |
| `off`      | オフ       | なし                                                    |
| `starting` | オン・無効 | `Starting…`                                             |
| `on`       | オン       | URL、Copy、QR コード、ログイン名、トレイに残る旨の 1 文 |
| `stopping` | オフ・無効 | `Stopping…`                                             |
| `failed`   | オフ       | `InlineMessage`(`tone="danger"`)で理由                  |

- Host と切断中で `off` / `failed` のとき、スイッチを無効にする。`on` のときは切断中でも止められる。
- スイッチは既存の `controls.switch` に `role="switch"` を付けて使う。
- URL はリンクにせず、選択できる文字列にする。Copy は `navigator.clipboard.writeText` で写し、成功で `notify.info`、失敗で `notify.error` を出す。
- QR コードは URL だけを含む SVG とし、`qrcode.react` の `QRCodeSVG` で描く。白地に黒、余白 4 モジュール、一辺 120px とする。配色はテーマに従わせない。読み取りに必要な明暗差を保つため。

### 2.3 パネルの外での表示

| 場所             | 表示と動作                                                                                                          |
| ---------------- | ------------------------------------------------------------------------------------------------------------------- |
| 左上のボタン     | `on` の間だけ、Host 名の右に公開中のアイコンを出す。`title` は `Browser access is on`                               |
| コマンドパレット | `SETTINGS` に `Browser access` を置き、Project / Host パネルを開く。直接の切替はしない。`atComputer` のときだけ出す |
| トレイ           | 2.4 節                                                                                                              |

コマンドパレットから開けるように、パネルの開閉は `AppShell` が持ち、`GlobalControlBar` を経て `ProjectHostSelector` へ `open` / `onOpenChange` として渡す。`ProjectHostSelector` の `anchor` は表示位置だけを表し、`open` になったときにボタンの位置から求める。

### 2.4 トレイ

ウィンドウがなく、公開を続けているときだけ存在する。

| 項目                                        | 動作                                                                                 |
| ------------------------------------------- | ------------------------------------------------------------------------------------ |
| ツールチップ                                | `on` は `Riffra: browser access is on`、`failed` は `Riffra: browser access stopped` |
| 左クリック                                  | `Open Riffra` と同じ                                                                 |
| 右クリック → `Open Riffra`                  | ウィンドウを作り直して前面に出し、トレイアイコンを消す                               |
| 右クリック → `Stop browser access and quit` | 5.3 節の手順で終了する                                                               |

公開が途中で失敗してもトレイは消さない。消すと、残っている Desktop と Host に触れる手段がなくなる。

## 3. 構成と責務

### 3.1 プロセス

`riffra web` は Desktop の子プロセスとして起動する。公開に関わるプロセスはすべて Desktop 本体の下に入り、単独では残らない。

```mermaid
flowchart TD
    DESKTOP["Desktop 本体"] --> WINDOW["ウィンドウ (WebView2)"]
    DESKTOP --> TRAY["トレイアイコン"]
    DESKTOP --> HOST["Host (riffra serve)"]
    DESKTOP -->|"stdin の接続で寿命を結ぶ"| WEB["riffra web"]
    HOST --> ENGINE["riffra-engine"]
    WEB -->|"Attached"| HOST
    DESKTOP -->|"公開設定の追加と削除"| TS["Tailscale Serve :8447"]
    TS --> WEB
```

Host の起動、所有、終了の規則は変えない。Desktop 本体が `--managed-by-client-pid` の相手として生き続けるため、ウィンドウがなくても Host は動き続ける。

### 3.2 ファイル

| 場所                                                     | 責務                                                               |
| -------------------------------------------------------- | ------------------------------------------------------------------ |
| `apps/desktop/src-tauri/src/browser_access/mod.rs`       | `BrowserAccessManager`。状態の正本、開始・停止、web プロセスの監視 |
| `apps/desktop/src-tauri/src/browser_access/tailscale.rs` | `tailscale` コマンドの実行と JSON の解釈                           |
| `apps/desktop/src-tauri/src/browser_access/gateway.rs`   | `riffra web` 子プロセスの起動、準備完了の待機、停止                |
| `apps/desktop/src-tauri/src/browser_access/commands.rs`  | Tauri コマンド                                                     |
| `apps/desktop/src-tauri/src/window_lifecycle.rs`         | 閉じる・トレイ・開き直す・終了。`lib.rs` の既存の終了処理も移す    |
| `apps/cli/src/web/mod.rs`、`apps/cli/src/args.rs`        | `--managed-by-stdin` と準備完了の通知                              |
| `apps/desktop/src/native/api/browser-access.ts`          | フロントエンドの API                                               |
| `apps/desktop/src/features/project/BrowserAccess.tsx`    | Host の欄に置く行                                                  |

Host の命令(`ControlCommand`)は増やさない。公開は Desktop シェルの機能であり、正準状態にも Host の状態にも属さない。

### 3.3 状態の型

`BrowserAccessManager` が唯一の正本で、画面とトレイはその写しを表示する。

```rust
#[derive(Clone, Debug, Serialize, TS)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum BrowserAccessMode {
    Off,
    Starting,
    On { url: String, login: String },
    Stopping,
    Failed { reason: String },
}

#[derive(Clone, Debug, Serialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct BrowserAccessState {
    pub revision: u64,
    pub access: BrowserAccessMode,
}
```

`revision` は状態が変わるたびに 1 増やす。画面は手元より小さい `revision` を捨て、取得の応答と通知が前後しても古い状態へ戻らないようにする。型は `types.rs` の `export_types` に加え、`npm run gen:types` で生成する。

### 3.4 シェルと画面の境界

| 種類     | 名前                       | 内容                                                     |
| -------- | -------------------------- | -------------------------------------------------------- |
| コマンド | `get_browser_access_state` | 現在の `BrowserAccessState` を返す                       |
| コマンド | `start_browser_access`     | 開始を終えるまで待ち、結果の `BrowserAccessState` を返す |
| コマンド | `stop_browser_access`      | 停止を終えるまで待ち、結果の `BrowserAccessState` を返す |
| イベント | `browser-access-changed`   | 変化のたびに `BrowserAccessState` を送る                 |

- 開始の失敗は `failed` として返す。コマンドの `Err` は、開始・停止・終了の処理中に呼ばれたとき(`invalidRequest`)と、シェル内部の失敗(`commandFailed`)に限る。
- 待ちを伴う処理は `spawn_blocking` で行う。
- 画面は `browser-access-changed` を購読してから `get_browser_access_state` を呼ぶ。状態は `HostMirrorState` に `browserAccess` として持つ。
- ブラウザ側の実装は、`browserUpdaterApi` と同じく `unsupported` を返す。

## 4. 公開の開始と停止

### 4.1 開始

`off` か `failed` のときだけ始められる。状態を `starting` に変えてから次を順に行い、すべて成功したら `on` にする。

1. **Tailscale の確認**: `tailscale status --json` から MagicDNS 名とログイン名を得る(4.3 節)。
2. **ポートの確認**: `tailscale serve status --json` で 8447 番の使用状況を調べる(4.4 節)。
3. **web の起動**: 接続中の Host を指定して `riffra web` を起動し、準備完了を待つ(4.5 節)。
4. **公開**: 8447 番が未使用なら `tailscale serve --bg --https=8447 http://127.0.0.1:4820` を実行し、2 と同じ方法で設定を確かめる。すでに Riffra の設定なら何もしない。

途中で失敗したら、この回に行ったことを逆順に戻してから `failed` にする。web を公開より先に起動するのは、つながらない URL を公開しないため。

### 4.2 停止

`on` のときだけ始められる。状態を `stopping` に変え、次を順に行って `off` にする。

1. **公開の取り消し**: 8447 番が Riffra の設定であることを確かめ、`tailscale serve --https=8447 off` を実行する。別の設定に変わっていたら触らない。
2. **web の停止**: stdin を閉じて終了を待つ(4.5 節)。

公開の取り消しに失敗しても web は必ず止める。その場合は `failed` にし、残った設定を消すコマンドを理由に含める。web が止まっていれば、設定が残っても曲には届かない。

### 4.3 Tailscale から得る値

| 値           | 取得元                                     |
| ------------ | ------------------------------------------ |
| 接続の有無   | `BackendState` が `Running`                |
| ホスト名     | `Self.DNSName` から末尾の `.` を除いたもの |
| ログイン名   | `User[Self.UserID].LoginName`              |
| HTTPS の可否 | `CertDomains` にホスト名が含まれる         |

`tailscale` は `PATH` から探す。どの呼び出しも stdin を閉じ、コンソールを出さず、10 秒で打ち切って子プロセスを終了させる。tailnet で Serve が許可されていないと、コマンドは許可を待って止まるため、時間制限は必須である。

### 4.4 8447 番の判定

`serve status --json` を次の 3 つに分ける。判定できない内容は「他で使用中」に含め、上書きしない。

| 判定          | 条件                                                                                                                                  | 動作     |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------- | -------- |
| 未使用        | `TCP["8447"]` がない                                                                                                                  | 追加する |
| Riffra の設定 | `Web["<ホスト名>:8447"].Handlers` が `/` だけで、`Proxy` が `http://127.0.0.1:4820`。かつ `AllowFunnel["<ホスト名>:8447"]` が真でない | 再利用   |
| 他で使用中    | 上記以外                                                                                                                              | 失敗     |

設定には所有者を示す印がない。同じポートから同じ宛先への設定は、作った手段によらず Riffra の設定として扱い、停止時に消す。

### 4.5 `riffra web` の起動と停止

```text
riffra --host <instance-id> web --origin https://<ホスト名>:8447 --allow-user <login> --managed-by-stdin
```

`RIFFRA_WEB_ROOT` には、Desktop の resource にある `riffra-resources/web` を渡す。

`--managed-by-stdin` は、起動した側が寿命を管理するための指定である。

| 項目       | 動作                                                                                         |
| ---------- | -------------------------------------------------------------------------------------------- |
| 準備完了   | 待ち受けを始めたら、stdout に `riffra web ready` の 1 行を出す。以後 stdout には何も書かない |
| 停止の合図 | stdin が閉じたら、`Ctrl+C` と同じ手順で終了する                                              |

コンソールを持たない Desktop からは `Ctrl+C` を送れない。stdin なら、正常な停止と Desktop の異常終了を同じ仕組みで扱える。

| Desktop 側の処理 | 規則                                                                                            |
| ---------------- | ----------------------------------------------------------------------------------------------- |
| 準備完了の待機   | 10 秒。超過か、先に終了したら失敗とする                                                         |
| stderr           | 専用スレッドで読み続け、`desktop.log` に記録する。最後の空でない行を失敗の理由に使う            |
| 停止の待機       | stdin を閉じて 7 秒。`riffra web` 自身の終了期限 5 秒に余裕を足した値で、超過したら強制終了する |
| 予期しない終了   | 監視スレッドが検知し、公開を取り消して `failed` にする。自動では再起動しない                    |

web は同じ Data Root で起動し直した Host に自分でつなぎ直す。Host の再接続では web を起動し直さない。

### 4.6 失敗の理由

| 原因                     | 画面に出す文                                                                                      |
| ------------------------ | ------------------------------------------------------------------------------------------------- |
| `tailscale` がない       | `Tailscale is not installed.`                                                                     |
| 接続していない           | `Tailscale is not connected. Sign in to Tailscale, then try again.`                               |
| タグ付きの端末           | `This computer is a tagged Tailscale device and has no user to allow.`                            |
| HTTPS が無効             | `Turn on HTTPS certificates in the Tailscale admin console, then try again.`                      |
| 8447 番が使用中          | `Port 8447 is already used by another Tailscale Serve service.`                                   |
| 公開コマンドの時間切れ   | `Tailscale did not finish publishing. Check that Serve is allowed for your tailnet.`              |
| web が起動しない・落ちた | `Browser access stopped: <stderr の最後の行>`                                                     |
| 公開の取り消しに失敗     | `Browser access stopped, but port 8447 is still published. Run: tailscale serve --https=8447 off` |
| その他のコマンド失敗     | `Tailscale reported an error: <stderr の最後の行>`                                                |

タグ付きの端末は `Self.Tags` が空でないことで判定する。

### 4.7 並行する操作

- 状態と子プロセスを 1 つの `Mutex` で守る。コマンドの実行とプロセスの待機はロックの外で行う。
- `starting` / `stopping` への遷移が操作の排他を兼ねる。処理中の別の開始・停止は拒否する。
- 監視スレッドは起動ごとの世代番号を持ち、現在の世代でなければ状態を変えない。
- 終了処理は新しい開始を拒否し、処理中の操作が終わるのを `Condvar` で待つ。開始処理は各段階の前に終了の有無を確かめ、始まっていれば巻き戻す。

## 5. ウィンドウとプロセスの終了

### 5.1 閉じる

`CloseRequested` は常に止め、確認用スレッドで次のどちらかに決めてから、メインスレッドで実行する。

| 公開の状態                    | 録音・書き出し中の確認 | 結果         |
| ----------------------------- | ---------------------- | ------------ |
| `starting` / `on`             | しない                 | トレイへ移る |
| `off` / `stopping` / `failed` | する                   | 終了する     |

トレイへ移るときは Host が動き続け、中断される作業がないため、確認しない。

トレイへ移る手順は次のとおり。順序を入れ替えない。

1. トレイアイコンを作る。失敗したらウィンドウを残し、エラーのダイアログを出す。
2. 画面の有無を表す `Presence` を `Window` から `Tray` に変える。
3. ウィンドウを破棄する。隠すのではなく破棄し、WebView2 のプロセスを終わらせる。
4. `RunEvent::ExitRequested` の `code` が `None` で `Presence` が `Tray` なら、`prevent_exit` で本体を残す。

単一起動のロックは手放さない。トレイにいる間の二度目の起動を、5.2 節の「開き直す」につなげるため。

### 5.2 開き直す

トレイの `Open Riffra`、左クリック、二度目の起動から行う。ウィンドウがあれば前面に出すだけにする。

1. 専用スレッドで `WebviewWindowBuilder::from_config` に `main` の設定を渡し、ウィンドウを作る。イベントの処理中に作ると Windows では停止するため、同じスレッドでは作らない。
2. 成功したら `Presence` を `Window` にし、トレイアイコンを消して前面に出す。失敗したらトレイを残し、エラーのダイアログを出す。

作成中の再要求は無視する。画面は通常の起動と同じ手順で `get_host_connection_state`、`get_bootstrap_state`、`get_browser_access_state` から復元する。

### 5.3 終了する

終了処理は `AppState::shutdown()` にまとめる。複数回呼ばれても 1 回だけ行い、受付側から順に止める。

1. 公開を取り消す
2. `riffra web` を止める
3. Host を止める(既存の `HostConnectionManager::shutdown`)

| 終了の入り口                            | `AppState::shutdown()` の呼び出し                                  |
| --------------------------------------- | ------------------------------------------------------------------ |
| ウィンドウを閉じて終了                  | `RunEvent::Exit`                                                   |
| トレイの `Stop browser access and quit` | 録音・書き出し中なら確認し、専用スレッドで呼んだ後に `app.exit(0)` |
| アップデート                            | `on_before_exit`                                                   |

`WindowEvent::Destroyed` では Host を止めない。ウィンドウの破棄は終了を意味しない。

### 5.4 異常終了

| 起きたこと           | 結果                                                                                               |
| -------------------- | -------------------------------------------------------------------------------------------------- |
| Desktop 本体が落ちた | web は stdin の切断、Host は PID の消滅を検知して終わる。8447 番の設定は残り、次の開始で再利用する |
| web が落ちた         | 公開を取り消し、`failed` にする                                                                    |
| Host が落ちた        | web は残り、ブラウザは再接続を待つ。Desktop の `Reconnect` で Host を起動し直すと復帰する          |

残った設定の先では何も待ち受けていないため、曲は公開されない。

## 6. アップデート

`riffra web` は Desktop の子孫なので、`ensure_installation_unused` の対象にならない。公開中でも、利用者が先に止める必要はない。CLI で起動した web は従来の規則どおり更新を止める。

更新後に公開を戻す手順は次のとおり。

1. `on_before_exit` で状態が `on` なら、`app_local_data_dir` の `browser-access-resume.json` に更新先の版を `{ "version": "<version>" }` として書く。その後 `AppState::shutdown()` を呼ぶ。
2. 起動時にファイルがあれば、読んだらすぐ消す。
3. 版が今の版と一致すれば、Host への接続後に公開を始める。一致しなければ何もしない。

ファイルを書けないときは記録を残して更新を続ける。公開の復帰は更新より優先しない。

## 7. 安全と制約

- **見られる相手**: `riffra web` の `Host`・`Origin`・ログイン名の確認をそのまま使う。許可するのは 4.3 節のログイン名 1 つだけで、画面から追加する手段は設けない。
- **離れた端末からの操作**: 公開の開始・停止はブラウザに出さない。Host の命令ではないため、`/api/commands` からも届かない。
- **記録**: ログには状態の変化と失敗の理由を残す。ログイン名とホスト名は残さない。
- **音声デバイス**: ブラウザへ送る音は、PC の音声デバイスの処理から取り出している。トレイで公開中もデバイスを使い続けるため、ASIO などの占有型では、他のソフトが同じ機材を使えないことがある。手放すには公開を止めて終了する。
- **スリープ**: PC がスリープするとブラウザから使えない。スリープの抑止はしない。

## 8. テスト

| 対象                | 確かめること                                                                                                                | 見逃すと起きること              |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------- | ------------------------------- |
| `tailscale.rs`      | `serve status` の JSON を未使用・Riffra の設定・他で使用中に分ける。宛先違い、パスの追加、Funnel 有効を「他で使用中」にする | 他のサービスの公開設定を壊す    |
| `tailscale.rs`      | `status` の JSON から値を得る。未接続、タグ付き、HTTPS 無効を区別する                                                       | 誤った URL や許可者で公開する   |
| `browser_access`    | 公開に失敗したとき、web を止めて `failed` になる                                                                            | 止める手段のない web が残る     |
| `browser_access`    | 古い世代の終了通知が、開始し直した後の状態を変えない                                                                        | 公開中なのに失敗と表示する      |
| `browser_access`    | 開始の途中で終了したとき、プロセスと公開設定が残らない                                                                      | 終了後も公開が続く              |
| `riffra web`        | `--managed-by-stdin` で stdin を閉じると終了する                                                                            | Desktop が落ちた後に web が残る |
| `BrowserAccess.tsx` | 状態ごとの表示と切替、古い `revision` の破棄。ブラウザの画面には行が出ない                                                  | 実際と違う状態を見せる          |

`BrowserAccessManager` は、`tailscale` と web プロセスの操作を trait 越しに受け取り、実物なしで試験する。

実機では次を確かめる。

1. オンにし、スマートフォンで QR コードから開いて音が鳴る。
2. ウィンドウを閉じても再生が途切れず、WebView2 のプロセスが消える。
3. トレイ、二度目の起動のどちらからも開き直せて、`on` と表示される。
4. トレイから終了すると、Riffra の全プロセスと 8447 番の設定が消え、他の Serve の設定は変わらない。
5. Desktop を強制終了すると web と Host が終わり、次回のオンが成功する。
6. 公開中にアップデートすると、再起動後に `on` へ戻る。

## 9. 依存関係と文書

| 種類              | 変更                                                                                  |
| ----------------- | ------------------------------------------------------------------------------------- |
| Rust              | `tauri` の feature に `tray-icon` を加える                                            |
| npm               | `@riffra/desktop` に `qrcode.react` を加える                                          |
| `README.md`       | 「ブラウザから聴く」を Desktop の操作中心に書き、CLI は画面のない PC の手順として示す |
| `architecture.md` | プロセスの表、起動と終了、Desktop の構成にトレイと子プロセスの web を反映する         |
| `ipc.md`          | 境界 G に Desktop からの起動、`--managed-by-stdin`、8447 番の扱いを反映する           |
| `ui-ux.md`        | Project / Host の説明とトレイの動作を反映する                                         |

永続文書には仕様だけを簡潔に書き、この設計書の手順や表を写さない。
