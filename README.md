# Riffra

**AI と人間が同じセッションで音楽を作る、ローカル完結型の AI ファースト DAW。**

デスクトップ GUI、ブラウザ、ヘッドレス CLI、MCP サーバー、独自楽譜言語 Score YAML が単一の制作状態を共有します。演奏や録音から、AI による作曲・編曲・ミキシング・オフラインレンダリング・映像向け可視化までを、クラウドに頼らず手元の環境で完結できます。

## 目次

- [なぜ Riffra なのか](#なぜ-riffra-なのか)
- [Score YAML — AI 親和性の高い楽譜言語](#score-yaml--ai-親和性の高い楽譜言語)
- [MCP / CLI によるヘッドレス操作](#mcp--cli-によるヘッドレス操作)
- [内蔵音源・内蔵エフェクト・VST3](#内蔵音源内蔵エフェクトvst3)
- [録音・演奏・音声エンジン](#録音演奏音声エンジン)
- [Visual 拡張性](#visual-拡張性)
- [利用の入り口](#利用の入り口)
- [ドキュメント](#ドキュメント)

## なぜ Riffra なのか

従来の DAW で AI と協調するには、MIDI の書き出しと取り込みを繰り返すか、GUI を外から自動操作するしかありませんでした。Riffra は最初から **人と AI が同じ Host とセッションを共有する構造** として設計されています。

```text
Desktop GUI  ──┐
MCP Server   ──┤
Headless CLI ──┼──▶ Riffra Host ──▶ Audio Engine / Offline Render
Browser      ──┘     └─ 正準状態・履歴・保存
```

- **双方向の共同制作**: GUI で作りかけた曲の続きを AI が MCP や CLI 経由で編曲し、AI が組んだ構成を GUI で開いて演奏・仕上げられます。AI 側の変更は起動中の GUI へ即座に反映されます
- **版の履歴と試聴**: 人間・AI・Score ファイルの変更はすべて単一の履歴に記録されます。Undo / Redo に加え、任意の版同士の差分確認や、再生位置を保ったまま過去の版を聴き比べる試聴も行えます
- **手元の端末から同じセッション**: ブラウザから同じ Host の曲を聴き、ミックスを整え、2 つの版を A / B で聴き比べられます
- **ローカル完結**: プロジェクト、録音、素材、履歴、プラグイン状態はすべて手元のディスクに保存され、制作にネットワーク接続を必要としません

## Score YAML — AI 親和性の高い楽譜言語

`score.yaml` は、LLM が曖昧さなく読み書きできるように設計された宣言的な音楽記述言語です。1 つの YAML ファイルに、曲の構成、コード進行、各パートの演奏、ドラム、音源・エフェクト・ミックスまでを記述できます。

```yaml
meta: { title: Night Sketch, bpm: 120, meter: 4/4 }
form:
  - { section: verse, bars: 2, tonic: C, scale: ionian }
  - { section: verse, bars: 2, tonic: F, scale: ionian }
sections:
  verse:
    chords: ['1:maj7 4:maj7', '5:7 1:maj7']
    parts:
      lead:
        instrument: lead
        phrase: ["(3 5 7)^!@96 . 1' . 3 . 2 . 1 - . . . . . . || 2' - . . 5 - . . 7 - . . 1' - - -"]
      keys:
        instrument: piano
        pedal: ['p--- ---- p--- ----', 'p--- ---- ---- ----']
        phrase: ['(c1 c3 c5 c7):8 (c1 c3 c5 c7):8 || (c1 c3 c5 c7):8~ (c1 c3 c5 c7):8']
      bass: { instrument: bass, relative_to: chord_bass, phrase: ['1:4 . 1:2 . | 1:4 . 5:3'] }
    drums: { kick: 'X... .... | X... ....', hat: 'xoxx xoxx | xoxx xoxX' }
    events:
      - { kind: mod_wheel, instrument: lead, value: 0.6, at: { bar: 1, step: 1 } }
instruments:
  lead:
    preset: LEAD/001-analog-saw-lead
    effects: [{ id: sat, native: { type: saturator, mode: tape, params: { drive_db: 2.5 } } }]
  piano: { source: { vst3: { plugin: Example Piano } } }
  bass:
    preset: BASS/001-clean-sub-bass
    register: bass
    effects:
      - id: duck
        native: { type: compressor, mode: clean, params: { threshold_db: -18, ratio: 4 } }
  kick: { preset: DRUM/001-hard-punch-kick, trigger_note_midi: 36 }
  hat: { preset: DRUM/002-closed-hat, trigger_note_midi: 42 }
mix:
  tracks: { lead: { sends: { room: -14 } } }
  buses:
    room:
      kind: return
      effects:
        - id: rev
          native: { type: reverb, mode: plate, params: { decay: 65, hp_hz: 120 } }
  sidechain: [{ from: kick, to: { instrument: bass, effect: duck }, level_db: 0, position: post }]
```

- **相対度数と音楽座標**: 音高は絶対 MIDI 番号ではなく調に対する相対度数 `1`〜`7` やコード構成音 `c1`〜`c13`、時間は小節・拍・16 分音符ステップで表現するため、転調やフレーズの再利用が容易です
- **厳格な検証**: 未定義の参照や小節長との不整合は読み込み時にエラーとして検出され、曖昧な推測で演奏を変えません
- **DAW との双方向同期**: `score.yaml` からプロジェクトを再構築できるほか、GUI で手直しした箇所を `history diff` で Score 上の位置つき差分として取得し、`score.yaml` へ書き戻す運用が可能です

## MCP / CLI によるヘッドレス操作

MCP サーバー `riffra mcp` と CLI `riffra` は、Desktop GUI と同じ Control Command を呼び出します。

- **セッションの把握と一括編集**: `session_read` で現在のトラック・クリップ・範囲を軽量に把握し、`session_edit` のバッチ適用で複数の変更を 1 回のトランザクションとして確定できます
- **制作操作の網羅**: トラック追加、MIDI やオーディオのクリップ編集、和声・フレーズ操作、音源・エフェクト・VST3 設定、ミキサーのバス・Send・Sidechain、オートメーション、録音、音声解析、トランスポート制御まで一貫して扱えます
- **非同期ジョブと Safe Mode**: Master・Stem・MIDI のオフライン書き出しや解析はジョブとして完了待機・キャンセルができます。音声ハードウェアが不要な環境では `--safe-mode` で Host を起動し、編集とオフラインレンダリングを実行できます

## 内蔵音源・内蔵エフェクト・VST3

外部プラグインを用意しなくても、内蔵のシンセサイザーとエフェクト群だけで作曲から音作り・ミックスまで完結できます。

- **60 種の内蔵音源**: Bass、Lead、Pad、Keys、Pluck、Mallet、Drum、Sequence、FX まで幅広く網羅しており、アナログ系・FM・ウェーブテーブル・グラニュラー・加算合成などの音色をそのまま使えます
- **16 種の内蔵エフェクト**: EQ、Compressor、Gate、Limiter、Utility、Transient Shaper、Filter、Delay、Phaser、Flanger、Tremolo、Clipper、Saturator、Bitcrusher、Reverb、Chorus を搭載しています。Compressor は Clean / Character、Saturator は Tape / Drive / Wavefold、Reverb は Plate / Room / Ambient のモードを備え、パラメータを Hz・dB・ms・% などの物理単位で扱えるため AI からも直感的に調整できます
- **VST3 とルーティング**: 外部 VST3 音源・エフェクトのスキャン、プラグイン画面の表示、状態保存に対応します。ミキサーは Group バス、Return バスへの並列 Send、任意のエフェクトへの Sidechain ルーティングを備えています

## 録音・演奏・音声エンジン

- **途切れない音声処理**: リアルタイム音声と VST3 プラグインは専用の音声エンジンプロセスで実行するため、編集やグラフ更新のあいだも再生が途切れず、プラグインの異常で制作状態が壊れません
- **原音と加工音の保存**: 録音は原音と加工音を同時に非破壊で保存し、使用した機器・ラック構成・録音条件などの由来を素材と結びつけて残します
- **演奏しやすい作業面**: タイムラインや MIDI エディターを開いたまま PC キーボードや画面パッドの Play Surface で演奏でき、プロジェクトから独立して入力・エフェクトを鳴らせる Rig も備えています

## Visual 拡張性

Riffra には編集画面とは別に、楽曲を観賞・録画向けに全幅表示する **Showcase モード**があります。

- **配信・動画向けレイアウト**: 作業領域に合わせる `Fit` に加え、`16:9` と `9:16` の縦横比レイアウト、上部バーや通知を隠すクリーン表示を備えています
- **データと描画の分離**: 描画用の時刻同期データ `VisualSnapshot` と描画インターフェース `VisualTheme` が分離されています。既定の `Studio Console` テーマではピアノロール、コードレーン、五度圏、ドラムレーンが再生位置に追従して描画され、同じ契約に沿って独自のビジュアライザテーマを拡張できます
- **汎用的な可視化データ `visual.json`**: `Export for Video` または `project export-visual` を実行すると、レンダラー本体や完成音声 `master.wav` とともに `visual.json` を書き出します。`visual.json` はテンポや拍子をすべて曲頭からの秒数へ展開済みの JSON で、曲長・テンポ・拍子・拍位置・セクション・コード進行・各トラックのノートやサステイン・ドラムレーンに加え、音源の操作・エフェクトの設定・ミックスの動きと配線を含みます。外部側で楽譜やテンポマップを再計算せずにそのまま描画へ使えるため、同梱レンダラーでの動画化だけでなく、Hyperframe などの外部映像制作ツールや独自の WebGL・Canvas 演出の入力データとしても活用できます

## 利用の入り口

| 入り口           | 用途                                                                                                                         |
| ---------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| **Desktop GUI**  | 演奏、低遅延監視、録音、タイムライン編集、音作り、Showcase 表示を行うメインアプリケーション                                  |
| **ブラウザ**     | 手元のスマートフォンなどから、同じ Host の曲を聴き、ミックスを整え、版を聴き比べる                                           |
| **MCP サーバー** | Claude や Codex などの MCP クライアントへ `riffra mcp` を登録し、stdio 経由で起動中の Host を操作                            |
| **CLI**          | `riffra` によるワンショット操作、`--interactive` の JSON Lines 対話、ヘッドレス Host 常駐 `serve`、既存 Host 接続 `--attach` |

MCP クライアントからはインストール済みの `riffra.exe` を指定し、`args` に `mcp` を渡して stdio 経由で接続します。`riffra mcp` は Host を自動起動しないため、先に Desktop アプリまたは `riffra serve` を起動しておく必要があります。起動中の Host が複数ある場合は、`riffra host list` で確認した ID を `args` に `["mcp", "--host", "<instance-id>"]` として指定します。

```json
{
  "mcpServers": {
    "riffra": {
      "command": "C:\\Users\\<user>\\AppData\\Local\\Riffra\\riffra.exe",
      "args": ["mcp"]
    }
  }
}
```

### ブラウザから聴く

スマートフォンや別の PC のブラウザから、[Tailscale](https://tailscale.com/) を通じて同じ曲を開けます。音は手元の端末で鳴ります。

1. PC で Tailscale にログインし、tailnet の HTTPS 証明書を有効にして、使う端末を同じ tailnet につなぐ
2. Desktop の左上から Project / Host パネルを開き、**Browser access** をオンにする
3. 表示された QR コードを読み取るか、URL を端末のブラウザで開く

- オンのままウィンドウを閉じると Riffra はトレイに残り、ブラウザからの利用は続きます。終えるときはトレイの `Stop browser access and quit` を選びます
- 使えるのは、この PC と同じ利用者で Tailscale にログインしている端末だけです
- Riffra を起動し直すとオフに戻ります。アップデートによる再起動では、公開中だった状態に戻ります
- PC がスリープするとブラウザから使えなくなります
- 公開中は PC の音声デバイスも使い続けます。ASIO などの占有型デバイスは、ほかのソフトから使えないことがあります
- Tailscale の HTTPS を有効にすると、PC の完全なホスト名が証明書の公開記録に載ります。知られて困る名前を付けないでください

画面のない PC では、CLI で Host と `riffra web` を起動し、Tailscale Serve で公開します。端末では `--origin` に渡した URL を開きます。

```powershell
riffra --data-root ./riffra-data serve
riffra web --origin https://<machine>.<tailnet>.ts.net --allow-user <login>
tailscale serve --bg --https=443 http://127.0.0.1:4820
```

CLI で起動した `riffra web` が動いているあいだは Desktop の更新が拒否されます。更新の前に止めてください。

## ドキュメント

| ドキュメント                                 | 内容                                                        |
| -------------------------------------------- | ----------------------------------------------------------- |
| [docs/score-yaml.md](docs/score-yaml.md)     | Score YAML 言語仕様：文法、音高・時間・奏法、音源・ミックス |
| [docs/architecture.md](docs/architecture.md) | システム構造と共通の仕組み：プロセス、状態モデル、永続化    |
| [docs/audio-engine.md](docs/audio-engine.md) | 音声実行の設計：投影、経路、録音、音源とプラグイン          |
| [docs/data-model.md](docs/data-model.md)     | 正準モデルのカタログと規則                                  |
| [docs/ipc.md](docs/ipc.md)                   | IPC 境界の契約                                              |
| [docs/ui-ux.md](docs/ui-ux.md)               | UI / UX 仕様：画面骨格、各領域・コンポーネントの操作        |
