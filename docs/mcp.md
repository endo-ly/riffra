# Riffra MCPサーバー

`riffra-mcp` は、起動中の Riffra Host を Model Context Protocol (MCP) のstdio経由で操作するサーバーである。正準状態、履歴、音声、プラグイン、Jobの処理はHostが所有し、MCPサーバーはツール定義、入力の解釈、Control要求の転送、結果の整形だけを担う。DesktopとCLIが使うControl Commandをそのまま呼び出すため、MCPから編集した内容はGUIへ即座に反映される。

## 利用の前提

MCPサーバーはHostを自動起動しない。先にDesktopを起動するか、`riffra --data-root <path> serve` でLive Hostを起動しておく。MCPサーバーとHostは同じOSユーザーのローカル環境で動かす。WindowsのHostへ接続する場合はWindows用の`riffra-mcp.exe`を使う。

サーバーは起動時にHostを1つ選ぶ。そのHostが終了すると、同じDataRootで起動し直したHostへ接続し直す。別のDataRootのHostへは切り替わらず、該当するHostがなければ`hostUnavailable`を返す。接続先を変えるときはMCPサーバーを再起動する。

| 状況                        | 動作                                         |
| --------------------------- | -------------------------------------------- |
| Hostが1件                   | そのHostへ接続する                           |
| Hostが0件                   | `no Riffra Host is running` で起動に失敗する |
| Hostが複数件                | 候補のinstance IDを表示して起動に失敗する    |
| `--host <instance-id>` 指定 | 指定したHostへ接続する                       |

## 起動

開発時はワークスペースのルートで実行する。

```powershell
cargo run -p riffra-mcp -- --host <instance-id>
```

`--host` を省略できるのは、接続できるHostが1件だけのときである。候補は `riffra host list` で確認する。

インストール済みのRiffraでは、`riffra.exe` と同じディレクトリ(既定 `%LOCALAPPDATA%\Riffra`)に `riffra-mcp.exe` が配置される。MCPクライアントには実行ファイルの絶対パスを指定する。

```json
{
  "mcpServers": {
    "riffra": {
      "command": "C:\\Users\\<user>\\AppData\\Local\\Riffra\\riffra-mcp.exe",
      "args": ["--host", "<instance-id>"]
    }
  }
}
```

`--host` はHostが複数ある場合だけ必要である。MCP通信には標準出力を使い、ログと接続エラーは標準エラーへ出す。起動に失敗した場合はクライアントのログまたは直接実行したときの標準エラーを確認する。

## ツールの呼び方

MCPツールは操作対象ごとにグループ化され、複数のControl Commandを持つツールは `action` で命令を選ぶ。`params` はControl CommandのcamelCase JSONと一致する。ツールの入力スキーマは、`action` の候補を列挙し、各actionが受け取る `params` 型を `action` の説明に示す（トップレベルの `oneOf` はクライアントが最初の分岐しか見せないことがあるため使わない）。呼び出しは選ばれたactionの `params` 型で検証され、未知のaction、未知のフィールド、必須値の欠落はHostへ送る前に拒否される。

```json
{
  "action": "insert",
  "params": {
    "clipId": "midi-clip:01...",
    "notes": [{ "pitch": "C4", "position": "1:1", "duration": "1/8" }]
  },
  "expectedProjectId": "project:01..."
}
```

JSON値を持つフィールド `<field>` は、`<field>File`（例: `notesFile`）へJSONファイルのパスを渡すこともできる。MCPサーバーは検証の前にファイルを読み、値を `<field>` として展開するため、大きな値を要求本文へ埋め込まずに済む。`<field>` と `<field>File` は同時に指定できず、相対パスはMCPサーバーの作業ディレクトリを基準に解決する。`session_edit` の `apply` では、各operationの `params` にも同じ規則が適用される。

`expectedProjectId` は要求の事前条件であり、`params` には含めない。Projectに属する命令で `expectedProjectId` を省略すると、Hostの現在のactive Projectがその要求だけに適用される。応答の `sequence` はその結果の正準シーケンスを表す。`conflict` は `expectedProjectId` が現在のactive Projectと一致しない場合、または実行中の状態変化により長期命令を安全に確定できない場合に返る。競合が返った場合は自動再送しない。

複数の変更を一度に確定する場合は `session_edit` の `apply` を使う。`operations` にはControl Command名とその `params` を並べ、TrackとClipは `trackName`/`clipName`、Deviceは `bind`/`@name` で参照できる。`operations[].command` に指定できるのは `session.apply` がバッチ実行できるCommandだけで、入力Schemaの `enum` に列挙される。全operationが成功したときだけ1回の変更として適用される。

クリップの結合は `clip_audio` または `clip_midi` の `merge` を使い、`params.firstClipId` に先頭、`params.secondClipId` に直後のクリップを指定する。同じトラック上で隣接することを要し、音声では同じ素材の連続範囲と一致したミックス設定、ループや内部フェードがないことも検証する。結合全体を一回のUndoで戻せる。

音源付きトラックの作成は `instrument` の `create_track` を使う。`params.name` と `params.source` を渡し、ライブラリ音源は `{"kind":"library","instrumentId":"builtin:<presetId>"}` または `user:<id>`、VST3は `{"kind":"vst3","pluginPath":"<absolute-path>"}` で選ぶ。VST3はHostのカタログで音源として検証済みのものを指定する。準備・検証・保存の失敗では空のトラックを残さず、成功時は `createdEntityIds.tracks` と `createdEntityIds.devices` で生成IDを返す。既存トラックへの割り当ては同じツールの `apply` または `vst3_set` を使う。

エフェクトは `effect` の `add` で追加し、VST3は `pluginPath`、内蔵エフェクトは `native`（`effectType` と任意の `params`）で選ぶ。内蔵エフェクトの複数パラメータは `session_edit` の `apply` で `effect.native.set` として並べ、1回の変更にまとめる。値は物理単位（Hz・dB・ms・%）で扱い、`device` の `parameter_list` が単位・範囲・正規化値を返す。

履歴は `history` ツールで扱う。`list` は今の版とscore baseを含む版の一覧を返し、`diff` は2つの版の曲の中身を比べて変わった範囲と項目を返す。`from: "scoreBase", to: "head"` でscore.yamlにまだない変更をScore上の位置つきで得られるため、人の変更や未反映の差分を確かめるときに使う。`restore` は指定した版（直線上の版かscore base）の曲の中身を新しい版として積み直し、`undo` / `redo` は直線の上を移動する。履歴はProjectと一緒に保存されるため、Hostを起動し直しても続きから戻せる。CLIとMCPからの確定はAgentとして記録される。

ScoreにリンクしたProjectでも、GUI・CLI・MCPからの編集はすべて受け付ける。Scoreが持つ部分を変えると未反映になり、そのあいだに外でYAMLが変わると、取り込まずに保留する。未反映の変更をScoreへ畳むのはAIの仕事である。`history` の `diff` を `from: "scoreBase", to: "head"` で読み、`score.yaml` を直し、`rebuild_score` で取り込む。

`project` の `write_score_plugin_state` はデバイスのVST3状態を、`write_score_audio` は音声クリップの素材を曲フォルダへ書き出し、`score.yaml` に書く値を返す。書き出し先は曲フォルダからの相対パスで指定し、曲フォルダの外へは書けない。どちらもProjectを変えず、版を積まない。

`rebuild_score` はリンク先のYAMLから作り直して新しい版を積む。作り直す前に未反映だったときは、応答の `residual` に、作り直す前の版と作り直した版の差分が `history` の `diff` と同じ形で入る。意図しない変化が残っていないかを確かめ、Scoreで書けない変化は人に伝える。未反映でなければ `residual` は省略される。捨てた変更は履歴に残るので `history` の `undo` で戻せる。`restore_score` は今の版のScore本文をリンク先のYAMLへ書き戻し、その版をscore baseにする。RiffraがYAMLに書き込むのはこの操作だけである。どれも実行できない場合は理由が `details` に入る。

通常の状況把握には `session_read` の `inspect` を使う。`session.get` は曲の中身と作業状態を含む全体が必要な場合だけ使う。音符やクリップの位置は、通常は音楽座標(`1:1`、`1/8`、`C4`)を使い、tickやMIDI値は必要な場合だけ扱う。音名の臨時記号はASCIIの`#`/`b`のほか、`♯`/`♭`/`𝄪`/`𝄫`も使える。

## 応答

成功時は `structuredContent` にControl Command名、sequence、結果種別、結果値が入る。生成されたID、Render Job ID、変更内容は結果値に残る。

```json
{
  "command": "music.note.insert",
  "sequence": 43,
  "result": {
    "type": "mutation",
    "value": { "createdEntityIds": { "midiNotes": ["note:01..."] } }
  }
}
```

`session.get` や `host.bootstrap` のように正準状態全体を返す命令は結果を縮小しない。通常のMutationは曲の中身全体を含めず、生成IDとsequenceだけを返す。

失敗時は `isError: true` とし、`structuredContent.error` にHostの `code`、`message`、`details` をそのまま残す。主なコードは次のとおり。

| code                 | 意味                                                                                       |
| -------------------- | ------------------------------------------------------------------------------------------ |
| `invalidRequest`     | 入力または要求が不正                                                                       |
| `conflict`           | Projectの前提または実行中の状態が要求時から変化した                                        |
| `commandFailed`      | コマンドの実行に失敗した                                                                   |
| `runtimeUnavailable` | Safe ModeなどでRuntime機能が使えない                                                       |
| `hostUnavailable`    | Hostへ接続できない、Hostが終了した、または期限内に応答がない（命令は続いている場合がある） |

存在しないツール名など、要求をツールへ振り分けられない失敗はJSON-RPCのプロトコルエラーになる。ツールが見つかった後の入力不正や実行失敗はツール結果のエラーになる。

## Job

Render、ステム、分析の測定、非同期スキャンはJob IDを返す。`job` ツールの `get` で状態を読み、`cancel` で中止する。`wait` は `get` を100ms間隔で参照し、`completed`、`failed`、`cancelled` のいずれかで終了する。`timeoutMs` を指定すると待機だけを打ち切る。待機のタイムアウトやMCPクライアントからのキャンセルはJob本体を中止しないため、中止が必要なら `cancel` を呼ぶ。

ステムのJobの結果には各Stemのファイル全体の測定だけが入り、セクションごとの測定は結果の `directory` の `render.json` に残る。

`wait` が成功するのはJobが `completed` になったときだけである。`failed`、`cancelled`、Jobが見つからない場合、タイムアウト、Host切断はエラーとして返す。

## 配布

Windowsのデスクトップ配布物では、`riffra-mcp.exe` をNSISインストーラーへ同梱する。ビルド時に `binaries/riffra-mcp-<target-triple>.exe` をステージングし、Tauriの `externalBin` として配置する。MCPサーバーはDesktopプロセスから自動起動されない。利用者がMCPクライアントへ実行ファイルを登録する。

MCPサーバーはHTTPを公開せず、Resources、Prompts、OAuth、独自のProject状態、独自のUndo履歴を持たない。Hostが提供するControl Commandの範囲を超える操作は行わない。
