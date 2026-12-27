# ブラウザから Riffra を使う 設計書

PC で動いている Riffra を、スマートフォンなどのブラウザから見て、聴いて、操作できるようにする。型名とファイルの位置は `d036bc85` のコードで確かめた。

---

## 1. 全体像

### 1.1 できること

- 1 つの URL を開くと、画面の小さい端末ではスマホ用の画面、それ以外では PC 用の画面が出る。どちらの端末でも、もう一方へ切り替えられる
- PC で鳴っている音が、そのままブラウザで鳴る。音量やミュートを変えると、すぐ音に出る
- 再生位置と Showcase は、端末で今聞こえている音に合わせて動く
- Showcase の種類を選べる。種類が増えても、画面側のコードは変わらない

演奏に使えるほど短い遅れ、2 台以上で同時に聴くこと、本人以外への公開は対象にしない。

### 1.2 構成

```mermaid
flowchart LR
    ENGINE["riffra-engine<br/>音を鳴らす"] -->|"音の写し"| HOST["riffra serve (Host)<br/>曲の状態を持つ"]
    DESKTOP["Desktop アプリ"] <-->|"命令・通知"| HOST
    WEB["riffra web<br/>中継"] <-->|"命令・通知・音"| HOST
    BROWSER["ブラウザ"] <-->|"HTTPS / WSS"| TS["Tailscale Serve"]
    TS <--> WEB
```

- 曲の状態を持つのは Host だけである。Desktop と `riffra web` は、同じ Host につながるクライアントとして対等に扱う
- `riffra web` は中継だけを行い、曲の状態を持たない。Host を起動せず、終わらせもしない
- 待ち受けは `127.0.0.1` に限り、暗号化と利用者の確認は Tailscale Serve に任せる

### 1.3 用語

| 名前            | 指すもの                                                          |
| --------------- | ----------------------------------------------------------------- |
| `app`           | PC 用の画面。Desktop アプリとブラウザの両方で使う                 |
| `mobile`        | スマホ用の画面。ブラウザでだけ使う                                |
| `OutputTap`     | 音声エンジンの最終出力の写しを取り出す口                          |
| 聴き手          | `OutputTap` の音を受け取っている接続。Host に最大 1 つ            |
| 消音            | 聴き手がいるあいだ、PC の音声デバイスへ渡す音だけを無音にすること |
| Showcase テーマ | Showcase の種類。`VisualTheme` の実装 1 つに対応する              |

---

## 2. 音をブラウザへ送る

### 2.1 境界

音は、命令や通知とは別の接続で送る。大きさも、遅れたときの扱いも違うためである。命令と通知は 1 つも失えないが、音は古いものから捨ててよい。

| 段                      | 受け取るもの           | 知らないこと             |
| ----------------------- | ---------------------- | ------------------------ |
| C++ `OutputTap`         | デバイスへ渡す直前の音 | 誰が聴くか、通信         |
| Host の聴き手           | 20 ms ごとの音の塊     | HTTP、ブラウザ           |
| `riffra web`            | Host からの音の塊      | 曲の状態、再生位置の意味 |
| ブラウザの `HostOutput` | WebSocket の音の塊     | 画面                     |
| 画面と `session`        | 聴いているかどうか     | 音の形式、ため方、通信   |

どの段も、詰まったら自分のところで古い音を捨てる。前の段を待たせないので、遅い端末が音声スレッドや命令を止めることはない。

### 2.2 C++: 取り出し口

`device/OutputTap.h` に置く。`AudioEngine` が 1 つ持ち、`AudioDeviceCallback` が参照する。

`AudioClock` は `timeline/RealtimeFrame.h` に置く。

```cpp
/// Copies the engine's final output for a listener outside the audio device.
class OutputTap final {
public:
    // Control side.
    void open(bool silenceDevice) noexcept;
    void close() noexcept;
    [[nodiscard]] bool deviceSilenced() const noexcept;

    // Device lifecycle side; the callback is stopped.
    void prepare(double sampleRate) noexcept;

    // Audio thread only. `clock` is the audio clock at the end of the block.
    void process(float* const* output, int channels, int samples, AudioClock clock) noexcept;

    // Reader thread only. Returns the clock at the end of the frames read.
    [[nodiscard]] int available() const noexcept;
    [[nodiscard]] AudioClock read(float* interleavedStereo, int frames) noexcept;
    void discard() noexcept;
    [[nodiscard]] double sampleRate() const noexcept;
};
```

- `audioDeviceIOCallbackWithContext` が、`renderPipeline.processBlock` の後に `process` を呼ぶ。緊急ミュートや出力過大で無音になったブロックも、鳴ったとおりに取り出される
- `AudioClock` は、`RealtimeFrame` の `clockGeneration` と `audioClockSample` である。`TimelineEngine::audioClock()` を足し、`AudioRenderPipeline::audioClock()` から返す。どちらもオーディオスレッド専用とする
- 写しは `juce::AbstractFifo` と、構築時に確保した 65,536 フレーム分のステレオ `float` に置く。空きが足りないブロックは丸ごと捨てる。オーディオスレッドで確保・ロック・待機をしない
- 書いた総フレーム数、その時点の `AudioClock`、サンプルレート、今のデバイスで書き始めた位置を `SeqLockFrame` で公開する。`read` は、読み終えた位置との差を引いて終わりの `AudioClock` を求める
- `prepare` は、書き始めの位置とサンプルレートを更新するだけとする。読み取り側が、それより前の残りを捨てる。デバイスを開き直しても、読み取りスレッドを止めずに済み、周波数の違う音が 1 つのブロックに混ざらない
- 出力が 1 チャンネルなら左右に同じ値を、2 チャンネル以上なら先頭の 2 つを使う。`nullptr` のチャンネルは無音とする
- `silenceDevice` が真のあいだ、写した後にデバイスのバッファを無音にする。解くときは 50 ms かけて音量を戻す
- 消音は `open` でだけ指定でき、`close` で必ず解ける。聴き手がいないのに PC が無音のまま残る状態を作れない

既存の `MuteReason` は使わない。危険な音を止める仕組みであり、取り出す音まで無音になる。

### 2.3 C++: 送り出し

`app/OutputTapPublisher.{h,cpp}` に置く。`open(bool silenceDevice)` で読み取りスレッドを始め、`close()` と破棄で止めて合流する。`AudioEngine::serve` の終了処理では、デバイスを閉じる前に閉じる。

- 開いているときの `open` は、消音の指定だけを変え、音を途切れさせない。閉じているときは、読み取りスレッドが最初に `discard` する
- 5 ms ごとに残りを見て、20 ms 分たまるごとに `outputBlock` を 1 つ送る
- サンプルは `[-1, 1]` に収めて 16-bit 整数へ変換し、リトルエンディアンのステレオ交互配置を Base64 にする
- 再生も録音もしておらず、無音が 1 秒続いたら送るのをやめる。再生が始まるか、無音でない音が出たら再開する。止めているあいだに端末の通信量と電池を使わないためである

契約（`wire/commands.rs`、`wire/messages.rs`）に次を足し、`SIDECAR_PROTOCOL_VERSION` を `9` にする。

| 種類     | 型                             | 内容                                                                                |
| -------- | ------------------------------ | ----------------------------------------------------------------------------------- |
| 命令     | `ephemeral` / `openOutputTap`  | `{ silenceDevice: bool }`。応答は `AudioStatus`                                     |
| 命令     | `ephemeral` / `closeOutputTap` | なし。応答は `AudioStatus`                                                          |
| イベント | `outputBlock`                  | `{ sampleRate: u32, clockGeneration: u64, audioClockSample: u64, samples: string }` |
| 状態     | `AudioStatus.deviceSilenced`   | `bool`。`OutputTap::deviceSilenced()` の値                                          |

`OutputQueue` に出力ブロック用のキューを足す。上限は 10 個で、超えたら古いものから捨てる。取り出す順は `control`、出力ブロック、`state`、`telemetry` とし、`control` を積んでも出力ブロックは消さない。

`AudioStatusBuilder::currentStatus` は `OutputTap` も受け取り、`deviceSilenced` を埋める。`contracts/sidecar/` に 2 つの命令と `outputBlock` の例を足し、`npm run gen:contracts` と `npm run gen:types` で生成物を更新する。

既存の標準出力を使う。48 kHz で毎秒約 256 KB と小さく、契約の検証・世代の管理・終了の検知・OS ごとの違いの吸収が既に備わっている。

### 2.4 Rust: 音声エンジンの監督

`riffra-engine` に `OutputBlockQueue` を置く。

```rust
/// One block of the engine's final output.
pub struct OutputBlock {
    pub sample_rate: u32,
    pub clock_generation: u64,
    pub audio_clock_sample: u64,
    /// 16-bit little-endian interleaved stereo.
    pub samples: Vec<u8>,
}

/// Bounded queue that drops its oldest block when the listener falls behind.
pub struct OutputBlockQueue { /* Mutex<VecDeque + closed>, Condvar */ }
```

- 容量は 10 個とする。`push` は待たない。`recv_timeout(Duration)` はブロック、時間切れ、閉鎖を区別して返す
- `EphemeralAudioControl` に `open_output_tap(silence_device: bool, queue: Arc<OutputBlockQueue>)` と `close_output_tap()` を足す
- `RuntimeControlState` に `output_tap: Option<OutputTapRequest>` を足す。`OutputTapRequest` は `silence_device` と `queue` を持つ。`restore_runtime_controls` は、これがあれば `SetEmergencyMute` より前に `openOutputTap` を送る。音声エンジンが再起動しても、消音の抜けた PC から音が出ることはなく、聴き手は同じ接続で聴き続けられる
- `outputBlock` は `HostEvent` にせず、`apply_event` から `output_tap` のキューへ直接渡す。古い世代のブロックは捨てる

`HostEvent` に載せないのは、音が状態の変化ではないためである。載せると、毎秒 50 個の音が全購読者への配信を通り、すべての `match` に関係のない分岐が増える。

`output_tap` の値は、開くときは命令を送る前に入れ、失敗したら除く。閉じるときも、命令を送る前に除く。閉じる途中で音声エンジンが再起動しても、消音が復元されることはない。

### 2.5 Rust: Host の聴き手

`riffra-control` の `ConnectionRole` を次の形に変え、`HelloRequest` に `#[serde(flatten)]` で持たせる。

```rust
#[serde(tag = "role", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum ConnectionRole {
    Command,
    Events,
    /// A server-to-client stream of the engine's final output.
    Output { silence_device: bool },
}
```

挨拶の後の `output` 接続は、既存の長さ付きフレームで生のバイト列を送る。`transport` に `write_frame_payload(writer, &[u8])` を足し、`write_frame` もこれを使う。

| 位置    | 内容                                     |
| ------- | ---------------------------------------- |
| 0〜3    | サンプルレート（`u32`）                  |
| 4〜7    | `clockGeneration`（`u32`。上位は落とす） |
| 8〜15   | `audioClockSample`（`u64`）              |
| 16 以降 | 16-bit 整数、ステレオ交互配置のサンプル  |
| 空      | 接続の確認。1 秒間ブロックがなければ送る |

数値はすべてリトルエンディアンとする。長さが 1 のフレームは終わりの知らせで、値 `1` は「別の聴き手に置き換えられた」を表す。Host はこれを送ってから接続を閉じる。

クライアント側は `LocalHostOutputStream` が受ける。`recv` は `OutputFrame::Block(Vec<u8>)` か `OutputFrame::Replaced` を返し、空のフレームは読み飛ばす。`connect` は、挨拶の代わりに失敗の `ControlResponse` が返ったら、その `ProtocolError` を返す。`StreamReader` の「読み取りスレッドを確実に止める」部分を、2 つの接続で使う。

`riffra-runtime` の `host/output.rs` に置く。

```rust
/// One connection receiving the engine's output; dropping it releases the tap.
pub(crate) struct OutputListener { /* id, queue, sender */ }

/// The thread that owns which connection listens and applies every change in order.
pub(crate) struct OutputListeners { /* sender, thread */ }

impl OutputListeners {
    pub(crate) fn attach(&self, silence_device: bool) -> Result<OutputListener, ProtocolError>;
    pub(crate) fn shutdown(self);
}
```

今の聴き手は、このスレッドだけが持つ。接続のスレッドは依頼を送って結果を待ち、`OutputListener` の `Drop` は「離れた」と送るだけとする。音声エンジンとのやり取りを、ロックを持たずに順番どおり行える。

| 出来事                             | 動作                                                                                                                                               |
| ---------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------- |
| 聴き始める                         | 前の聴き手に「置き換えられた」と知らせてキューを閉じ、`open_output_tap` を送ってから挨拶を返す                                                     |
| 聴き始めに失敗する                 | `ErrorCode::RuntimeUnavailable` の失敗応答を返して閉じる。前の聴き手がいたなら、離れたときと同じ後始末をする。Safe Mode では何も送らずに失敗とする |
| 置き換え済みの聴き手が離れる       | `id` が今の聴き手と違うので、何もしない                                                                                                            |
| 消音していた聴き手が離れる         | `runtime.pause()` の結果を待ってから `close_output_tap` を送る                                                                                     |
| 消音していた聴き手が録音中に離れる | 一時停止せず、`close_output_tap` だけを送る                                                                                                        |
| 消音していなかった聴き手が離れる   | `close_output_tap` を送る                                                                                                                          |
| 一時停止に失敗する                 | `warn` で記録し、消音は解く。Host が操作できないまま PC が無音で残ることを避ける                                                                   |
| Host の終了                        | `request_shutdown` の直後にスレッドを止める。新しい依頼を拒み、今の聴き手を閉じて後始末をしてから、既存の終了手順へ進む                            |

聴き手を 1 つに限り、新しい接続を優先するのは、通信の切れた古い接続が残っていても、つなぎ直せばすぐ聴けるようにするためである。消音した聴き手が離れたら一時停止するのは、通信が切れた瞬間に、誰もいない部屋の PC から音が鳴り出すことを防ぐためである。

### 2.6 `riffra web`: 音の中継

`apps/cli/src/web/output.rs` に `GET /api/output?silenceDevice=<bool>` を置く。

- `HostSessionClient` に `open_output_stream(silence_device)` を足し、通知と同じく、入れ替わった Host へ追従する。Host の `output` 接続を開けてから WebSocket を確立する。開けなければ `503` と Host の失敗理由を返す
- 読み取りスレッドから、容量 10 の `tokio::sync::broadcast` で渡す。追いつかない分は古いものから捨てる
- ブロックは中身を変えず、1 つを 1 つのバイナリメッセージで送る
- 疎通の確認、時間切れ、閉じ方は `events.rs` と同じ値と処理を使う。共通部分は `web/socket.rs` に移す。応答のなくなった端末は 15 秒以内に切れ、2.5 節の規則で PC が一時停止する

### 2.7 ブラウザ: 再生

`apps/desktop/src/native/output/` に置く。

| ファイル             | 役割                                                              |
| -------------------- | ----------------------------------------------------------------- |
| `host-output.ts`     | `HostOutput` インターフェース                                     |
| `web-host-output.ts` | `AudioContext` と WebSocket の寿命、つなぎ直し                    |
| `playout-buffer.ts`  | ためる量の管理と、サンプルレートの変換。DOM に依存しない          |
| `playout.worklet.ts` | `playout-buffer.ts` を `AudioWorkletProcessor` として動かす       |
| `heard-transport.ts` | `transport-status` を、その音が聞こえる時刻まで待たせる（2.8 節） |

```ts
export type HostOutputState =
  | { readonly kind: 'idle' }
  | { readonly kind: 'connecting' }
  | { readonly kind: 'listening' }
  | { readonly kind: 'failed'; readonly reason: string };

/** The Host's sound played on this device. */
export interface HostOutput {
  readonly state: HostOutputState;
  subscribe(listener: () => void): () => void;
  /**
   * Must be called synchronously from a user gesture. Resolves once the Host
   * sends its output here; rejects when it cannot. Does nothing while listening.
   */
  start(silenceDevice: boolean): Promise<void>;
  setDeviceSilenced(silenceDevice: boolean): void;
  stop(): void;
}
```

`listening` は、Host の `output` 接続が開いていることを表す。停止中は音の塊が届かないので、音が届いたかどうかでは決めない。

`HostChannel` に `readonly output: HostOutput | null` を足す。Desktop アプリでは PC のスピーカーで聴くので `null`、`WebHostChannel` では `WebHostOutput` とする。`NativeApi` にもそのまま出し、`preview-api.ts` では `null` とする。

ためる量は次の規則で動かす。

| 項目           | 規則                                                                                                                                        |
| -------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| 鳴らし始め     | 120 ms 分たまってから                                                                                                                       |
| 速さの調整     | 残量を 1 秒の時定数でならし、`入力の周波数 ÷ 出力の周波数 × (1 + clamp((残量 − 120 ms) ÷ 120 ms × 0.005, ±0.005))` で読み進める。補間は線形 |
| 足りなくなった | 無音を出し、120 ms たまるまで待つ                                                                                                           |
| たまりすぎた   | 残量が 400 ms を超えたら、古いものを捨てて 120 ms に戻す                                                                                    |
| 周波数の変化   | ためたものを捨て、鳴らし始めからやり直す                                                                                                    |

速さを調整するのは、PC と端末の時計が一致せず、放っておくと必ず足りなくなるか、たまり続けるためである。

- 消音の切り替えは、新しい指定の接続を開き、開いてから古い接続を閉じる。Host では聴き手の置き換えになるので、再生は止まらない
- 聴いている途中で切れたら、1・2・4・8・10 秒の間隔でつなぎ直し、以後は 10 秒ごとに続ける。画面が再び見えたときと、通信が戻ったときはすぐ試す。Host が先に「離れた」と判断していれば、消音中の再生は一時停止している。そのときは、つながった後の再生を利用者が始める
- 別の端末に置き換えられたときは、`riffra web` が `OutputFrame::Replaced` を受けて WebSocket を `4001` で閉じる。このときはつなぎ直さず `idle` に戻る。2 台が互いに奪い合うことを防ぐ
- 接続の世代を番号で持ち、古い接続から遅れて届いた音と失敗を捨てる
- `vite.web.config.ts` の `assetsInlineLimit` を `0` にする。小さなワークレットやフォントが `data:` URL として埋め込まれると、`riffra web` の `Content-Security-Policy` に拒まれる
- 聴いていて、再生中で、画面が見えているあいだは、`navigator.wakeLock` で画面が消えないようにする。取得できなくても再生は続ける

### 2.8 再生位置を聞こえている音に合わせる

端末の音は PC より 200〜300 ms 遅れる。PC の再生位置をそのまま使うと、Showcase の光とトラックの再生線が、音より先に動いてしまう。

`TransportStatus` は、もともと `clockGeneration` と `audioClockSample` を持つ。音のブロックも同じ時計の値を持つので、この 2 つを突き合わせる。

1. `riffra web` は `transport-status` と `audio-meters` も `/api/events` で送る
2. `listening` のあいだ、`WebHostChannel` は届いた `transport-status` を `HeardTransport` に渡し、画面へはまだ伝えない
3. ワークレットは、ブロックを鳴らし終えるたびに、その時計の値を知らせる
4. `HeardTransport` は、`AudioContext.outputLatency` だけ待ってから、その値以前の `transport-status` のうち最も新しいものを伝える
5. 次のときは待たせずに伝える。聴いていないとき、ためた音がなく状態が `playing` でないとき、受け取って 1 秒たったとき

`transport.seek` と `transport.go-to-start` を送ったら、その時点までに受け取った最も新しい `appliedCommandSequence` 以下の `transport-status` は捨てる。触った位置へ動いた再生線が、移動前の音に引き戻されることを防ぐ。それより新しいものが届くか、1 秒たつか、`clockGeneration` が変わったら、この扱いを終える。音声エンジンの再起動で番号が戻っても、再生位置は止まらない。

この処理は `WebHostChannel` の中で終わり、`session` と画面は今と同じ `transport-status` を受け取る。どの Showcase テーマも、何もしなくても音に合う。

メーターは待たせない。0.3 秒の差は音量の確認に影響しない。

### 2.9 再生ボタン

`session` に `usePlaybackControl()` を足し、`app` の `TransportControls` と `mobile` の下の帯の両方で使う。

| Host       | この端末の音      | ボタン   | 押したとき                                 |
| ---------- | ----------------- | -------- | ------------------------------------------ |
| 停止       | どれでも          | `Play`   | 音をつなぎ、つながってから Host を再生する |
| 再生中     | `listening`       | `Pause`  | Host を一時停止する。音の接続は保つ        |
| 再生中     | `idle` / `failed` | `Play`   | 音をつなぐだけで、Host へは命令を送らない  |
| 再生準備中 | どれでも          | 回転表示 | Host を停止する                            |
| どれでも   | `connecting`      | 回転表示 | 音の接続をやめる                           |

`output` が `null` の Desktop アプリでは、「この端末の音」を常に `listening` とみなす。

停止中に押したときは、`HostOutput.start` の完了を待ってから `transport.play` を送る。先に再生すると、曲の頭が端末に届かず、消音するはずの PC から一瞬音が出る。つなげなかったときは再生せず、理由をトーストで示す。

この規則はボタンではなく `session` の操作に置く。`session/commands/listening.ts` の `withListening(operation)` が、つないでから操作を実行する。音を出す操作はすべてこれを通す。

- `transport.play` と `transport.togglePlayback`（Space キーを含む）
- `history.playRange` と `history.startAudition`
- `asset.preview`、`instrument.preview`、`take.comparison.start`

ブラウザは操作の中でしか音を始められないので、`withListening` は、押した処理の中で同期的に呼ぶ。`usePlaybackControl()` は、上の表の表示を決めるだけとする。

`AudioStatus` が使えない状態（`faulted`・`offline`）では `Play` を無効にし、`AudioStatus.message` を示す。

### 2.10 PC 側の表示

`AudioStatus.deviceSilenced` が真のあいだ、Desktop アプリの通知バーに `Computer speakers are off while another device is listening` を `info` で出す。PC の前に戻った人が、音の出ない理由を分かるようにする。

---

## 3. 画面の切り替え

### 3.1 入り口

```text
src/main.tsx            Desktop アプリの入り口 → app
src/web/main.tsx        ブラウザの入り口       → ScreenSwitch → app または mobile
src/web/ScreenSwitch.tsx
src/app/                PC 用の画面
src/mobile/             スマホ用の画面
```

- `SessionProvider` と `useSessionRuntime` は、画面より上に置く。`AppShell` にある `useSessionRuntime` を `session/SessionRuntime.tsx` に移し、2 つの入り口で使う。画面を切り替えても、接続・選択・音は途切れない
- `SessionRuntime` は、つながるまでの待ちや失敗も扱う。`mobile` は、最初の接続が済むまで `Connecting…`、失敗したら理由と `Retry` を出す
- `ScreenSwitch` は `app` と `mobile` を別々に `lazy` で読み込む。スマホに PC 用のコードを読ませない
- `riffra web` は `/` に `web.html` を返す。画面ごとの URL は作らない

`app` と `mobile` は別々に作り、互いに参照しない。違うのは大きさだけでなく、触り方と、一度に見せる量だからである。1 つの部品に両方の触り方を持たせると、片方の変更がもう片方を壊す。

### 3.2 選び方

`src/web/device-screen.ts` が決める。

1. `localStorage` の `riffra.screen` が `app` か `mobile` なら、それを使う
2. なければ、`screen.width` と `screen.height` の小さい方が 600 未満なら `mobile`、それ以外は `app` とする。向きを変えても結果は変わらない
3. 利用者が切り替えたときだけ `riffra.screen` に書く

切り替えの操作は、`ScreenSwitch` が `AppShell` に `onOpenMobileView`、`MobileShell` に `onOpenDesktopView` として渡す。`app` では上部バーとコマンドパレットに `Mobile view`、`mobile` では Menu に `Desktop view` を出す。Desktop アプリでは渡さないので、出ない。

小さい端末で `app` を開くときは、`viewport` の `width` を `1100` にする。画面全体が縮んで収まり、2 本指で拡大できる。`mobile` では `device-width` に戻す。

### 3.3 依存

| 層       | 使えるもの                                                                                                                                                     |
| -------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `web`    | `app`、`mobile`、`session`、`native`、`shared`、`styles`                                                                                                       |
| `app`    | `features`、`session` 以下、`shared`、`styles`                                                                                                                 |
| `mobile` | `features/showcase`、`features/timeline/content`、`features/timeline/model`、`features/timeline/hooks/useWaveformAnalyses`、`session` 以下、`shared`、`styles` |

`eslint.config.js` の `no-restricted-imports` で強制する。`features` 以下から `web`・`app`・`mobile` は参照できない。

`features/timeline/content/` には、クリップの中身の絵だけを置く。

| 部品            | 内容                                                                 |
| --------------- | -------------------------------------------------------------------- |
| `ClipNotes`     | `MidiClipView` の `notesPath` と SVG                                 |
| `AudioWaveform` | 今の `AudioWaveform`                                                 |
| `rulerBars`     | `TimelineRuler` の小節の並びの計算。`features/timeline/model` に置く |

選択・移動・端の調整は `MidiClipView` と `AudioClipView` に残す。

### 3.4 PC の前でだけ使う操作

ファイルの選択や録音は、ブラウザからは意味を持たないか、離れた場所の PC を動かしてしまう。`HostChannel` に `readonly atComputer: boolean`（Desktop は `true`、ブラウザは `false`）を足し、`session` の `useAtComputer()` で読む。

`false` のとき、`app` は次を表示しない。

| 分類                | 操作                                                                                                                                                                  |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| ファイル            | MIDI・Project・Score の取り込みと書き出し（トラックへのファイルのドロップを含む）、`Link another Score…`、`Export for Video`、`Mixdown`、書き出し履歴、欠落の付け替え |
| 入力と録音          | 録音、Rig、Play Surface、ライブ入力の切り替え、MIDI の待ち受け                                                                                                        |
| PC に開くウィンドウ | プラグインの画面、プラグインの試奏                                                                                                                                    |
| PC の設定           | 音声設定、プラグイン走査、アプリの更新                                                                                                                                |

`useWorkstationStartup` は、Rig の一覧と録音の一覧の読み込みだけをどちらでも行う。機器の調査・MIDI の待ち受け・起動時の復元は `atComputer` のときだけ行う。`useLivePlay` は、トラックを選ぶと自動で `midi.target.set` を送るので、`atComputer` のときだけ働かせる。更新の確認（`checkOnStartup`）も同じとする。ブラウザで開いただけで PC の機材が動くことも、拒まれた命令の失敗が並ぶこともない。

ドラッグ中の一時値（`*.preview` の命令）は、ブラウザから送らない。一時値は確定の命令が届くまで鳴り続けるので、途中で切れると、保存された値と違う音が残る。`WebHostChannel.dispatch` がこれらを送らずに完了とし、確定の命令だけを送る。`asset.preview` と `instrument.preview` は素材の試し聴きなので送る。

---

## 4. スマホ用の画面

### 4.1 骨格

全画面・縦横で、同じ 3 段を使う。

| 段     | 高さ  | 内容                                                              |
| ------ | ----- | ----------------------------------------------------------------- |
| 上の帯 | 52 px | 曲名（押すと曲の一覧）、同じ幅の `Edit` / `Showcase`、`⋯`（Menu） |
| 中央   | 残り  | 選んだ画面                                                        |
| 下の帯 | 68 px | 再生ボタン、再生位置、位置を動かす帯、ループ                      |

- Showcase では、`Edit` / `Showcase` の左に、今の枠を示す小さなボタンを出す。押すたびに `Fit`、`16:9`、`9:16` の順に替わる。縦横で同じ位置に置き、上の帯の高さは変えない
- 上下の帯には、端末の切り欠きを避ける余白（`env(safe-area-inset-*)`）を足す
- 指で触れる部品は、縦横とも 44 px 以上とする。トラックの `M` と `S` は幅 36 px とし、間を空けず行の高さいっぱいを触れる範囲にする
- 切れているあいだは上の帯の下に `Reconnecting…` を出し、編集と再生の部品を無効にする。画面の内容は残す
- 文言は英語、色と文字は共通のデザイントークンを使う

`Edit` と `Showcase` は、`session` の `workspace.viewMode` を使う。`app` と切り替えても同じ画面のままになる。

### 4.2 Edit

左に幅 160 px のトラック名・`M`・`S`、右にクリップを並べる。1 行の高さは 56 px とする。トラック名は 2 行まで出し、入りきらない分は `…` で省く。

| 操作                   | 結果                                                                                                              |
| ---------------------- | ----------------------------------------------------------------------------------------------------------------- |
| 1 本指で動かす         | 縦横に移動する。左の列は横に動かず、目盛りは縦に動かない                                                          |
| 2 本指で広げる・縮める | 指の中心を保ったまま、時間の幅を変える。4 分音符あたり 96 px から、曲全体が収まる幅（2 px より広ければ 2 px）まで |
| 目盛りを押す           | その位置へ移動する                                                                                                |
| トラック名を押す       | トラックの操作を開く                                                                                              |
| `M` / `S` を押す       | ミュート・ソロを変える                                                                                            |

- 開いたときは、曲全体が横幅に収まる幅にする。4 分音符あたり 2 px を下回るときは 2 px とする
- 再生中は、再生線が右端の手前 20% に来たら、再生線が左端に来るまで送る。利用者が動かしたら追うのをやめ、再生位置が見える範囲に戻るか、次に再生したときに再び追う
- 重なったクリップは、`buildTrackTimeline` のレーンに従って行の高さを等分する
- クリップの選択・移動・音符の編集は置かない。必要なときは `Desktop view` を使う
- トラックがなければ `No tracks yet` を出す

### 4.3 Showcase

`features/showcase` の `ShowcaseStage` を使う。枠は `app` と同じ `Fit`・`16:9`・`9:16` から上の帯で選び、`workspace.showcaseFrame` を共有する。`Fit` を端末の縦横に合わせて並べるのはテーマの仕事とする（5 章）。

クリーン表示は `app` の `ShowcaseWorkspace` に残し、`ShowcaseStage` は、枠と、テーマの中で色分けを選べるかどうかを引数で受け取る。`mobile` では色分けを `Visual` で選ぶので、テーマの中には出さない。曲にクリップがないときは、`app` と同じ `Nothing to visualize yet` を出す。

### 4.4 シート

`shared/ui/Sheet.tsx` を足し、`Modal` と同じ `overlayStack` を使う。中身と並びは縦横で同じとし、出し方だけを向きで変える。

| 向き   | 出し方                                                                                                                                       | 閉じ方                     |
| ------ | -------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------- |
| 縦持ち | 画面の下から、横幅いっぱいのシートを出す                                                                                                     | 下へ引く、または外側を押す |
| 横持ち | 上の帯のすぐ下、右端に、幅 320 px のポップオーバーを出す。高さは中身に合わせ、下の帯にかかる前で止めて中を縦に動かす。後ろの画面は暗くしない | 外側を押す                 |

| シート    | 内容                                                                                            |
| --------- | ----------------------------------------------------------------------------------------------- |
| 曲の一覧  | 曲を選んで開く。`Opens on the computer too` と示す                                              |
| トラック  | 音量、`Mute`、`Solo`、`Sound`。音量は指を離したときに送る                                       |
| `Sound`   | VST3 はプリセット、内蔵音源は同じカテゴリの音源から選ぶ                                         |
| Menu      | `Visual`（Showcase のときだけ）、`Undo`、`Redo`、`History`、`Computer speakers`、`Desktop view` |
| `Visual`  | 色分け、テーマの選択                                                                            |
| `History` | 版の一覧と変更点。`Before` / `After` / `Restore`                                                |

`Computer speakers` は、入なら PC でも鳴らし、切なら消音する。初期値は切とし、`localStorage` の `riffra.computerSpeakers` に保存する。

### 4.5 版の聴き比べ

既存の `audition.start` を使う。Host が版を PC の再生に差し替えるので、その音がそのまま端末に届く。端末のための書き出しは作らない。

- 変更点の行を開くと `Before` と `After` が出る。範囲はその変更の範囲とする。最初に押したとき、その範囲をループにして再生を始めてから、選んだ版に差し替える
- 前の版をそのまま差し替えて鳴らせないときは、Host が書き出しを終えるまで `Preparing…` を出す
- `Before` は変更前の版、`After` は変更後の版を `audition.start` で鳴らす。`After` が今の版なら `audition.stop` とする
- 範囲の計算と再生の手順は `HistoryPanel` と同じである。`HistoryPanel` から `rangeInSessionTicks` を `model/revision-rows.ts` へ、ループ範囲の設定から再生までを `session/commands` の `history.playRange` へ移し、両方で使う
- 差し替えているあいだは、`Playing version #<番号>` と `Back to current` を上の帯の下に出す

---

## 5. Showcase テーマを増やす

### 5.1 一覧

テーマの一覧は `packages/visual-renderer/src/themes/index.ts` に置く。`VisualThemeEntry` の型は `packages/visual-renderer/src/types.ts` に置く。

```ts
// packages/visual-renderer/src/types.ts
export interface VisualThemeEntry {
  readonly id: string;
  readonly name: string;
  readonly description: string;
  create(): VisualTheme;
}
```

```ts
// packages/visual-renderer/src/themes/index.ts
/** Every Showcase theme, in the order the pickers show them. The first is the default. */
export const VISUAL_THEMES: readonly [VisualThemeEntry, ...VisualThemeEntry[]] = [studioConsole];

/** The theme with `id`, or the default when the id is unknown. */
export function visualThemeEntry(id: string | null): VisualThemeEntry;
```

- テーマを足す作業は、`themes/<id>/` を作り、この一覧に 1 行加えることだけとする。`app`・`mobile`・`session` は変えない
- `id`・`name`・`description` は `VisualThemeEntry` だけが持ち、`VisualTheme` からは除く
- すべてのテーマがすべての枠に対応するので、`VisualTheme.supportedLayouts` は除く
- `Export for Video` の `visual-renderer.js` も同じ一覧を公開する。`createStudioConsoleTheme` の公開はやめ、`agents/skills/riffra-headless/SKILL.md` の使い方を `visualThemeEntry('studio-console').create()` に改める

### 5.2 選択

`session` の `WorkspaceState` に `showcaseThemeId: string | null` を足し、`localStorage` の `riffra.showcaseTheme` に保存する。見る端末の好みであり、曲の内容ではないので、Host にも Project にも保存しない。

- `mobile` の Menu の `Visual` で、`features/showcase/ThemePicker.tsx` を使って選ぶ。`app` には選ぶボタンを置かない
- `ShowcaseStage` は `showcaseThemeId` が変わったら、今のテーマを `unmount` し、新しいテーマを `mount` する。再生は止めない
- `mount` の完了を待つあいだに別のテーマが選ばれたら、古いテーマの完了を無視する

### 5.3 テーマが守ること

| 項目   | 内容                                                                                    |
| ------ | --------------------------------------------------------------------------------------- |
| 枠     | `16:9`・`9:16`・`free` のすべてに対応する                                               |
| `free` | 幅 320 px 以上、高さ 220 px 以上のどの縦横比でも、はみ出さず重ならない                  |
| 大きさ | 並べ方は、渡された `container` の大きさで決める。端末の種類やウィンドウの大きさを見ない |
| 時刻   | 描く内容は `render` に渡された `timeSec` だけで決まる。自分の時計を持たない             |
| 片付け | `unmount` で、足した要素・イベント・フレームの予約をすべて外す                          |

`studio-console` は、`free` で次のように並べる。

| 大きさ                   | 並べ方                                                                                 |
| ------------------------ | -------------------------------------------------------------------------------------- |
| 高さが 420 px 未満       | 譜面の右に、調と五度圏だけを残す。色の凡例は隠す                                       |
| 縦長で、幅が 600 px 未満 | 上に調と五度圏を低い帯として横に並べ、その下で譜面を横幅いっぱいに使う。色の凡例は隠す |
| ほか                     | 譜面の右に、調、五度圏、色の凡例を縦に並べる                                           |

1 つのテストが `VISUAL_THEMES` を順に取り出し、すべてのテーマについて `mount`・`render`・`unmount` を各枠で確かめる。テーマを足すと自動で対象になる。

---

## 6. `riffra web`

### 6.1 起動

```text
riffra web --origin <URL> --allow-user <LOGIN>... [--port <PORT>] [--host <INSTANCE_ID>]
```

| 状況                                 | 動作                                                                |
| ------------------------------------ | ------------------------------------------------------------------- |
| Host がない                          | 起動せずに終わり、先に Host を起動するよう示す                      |
| Desktop を後から開く                 | Desktop は動いている Host につながる。`riffra web` は影響を受けない |
| Desktop が起動した Host で使っている | Desktop を閉じると Host が終わり、ブラウザは `Reconnecting…` になる |
| 同じデータフォルダで Host が再び動く | `riffra web` を起動し直さなくても、ブラウザがつなぎ直す             |
| Desktop を閉じた後も使う             | `riffra serve` を先に起動し、Desktop はそこへつなぐ                 |

### 6.2 経路

| 経路                 | 内容             |
| -------------------- | ---------------- |
| `GET /`              | `web.html`       |
| `GET /assets/*`      | 画面のファイル   |
| `POST /api/commands` | 命令             |
| `GET /api/events`    | 通知の WebSocket |
| `GET /api/output`    | 音の WebSocket   |

すべての要求に、今の `WebGuard`（公開 URL と Tailscale のログイン名の確認）を通す。`Origin` の確認は、WebSocket であることを条件に全経路で行い、経路名での判定は除く。

### 6.3 受け付ける命令

`commands.rs` の `is_exposed` を `web_access(&ControlCommand) -> WebAccess` に置き換える。`WebAccess` は `Allowed` と `ComputerOnly` とし、全バリアントを `_` なしの `match` で分ける。命令を足したときに、決め忘れがコンパイルエラーになる。

| 群        | `ComputerOnly` にする命令                                                                                                                 |
| --------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| Canonical | `asset.import-midi`、`instrument.save`、`instrument.export`、`plugin.state.import`、`missing.relink`、`missing.replace-plugin`、`score.*` |
| Project   | `project.import`、`project.import-score`、`project.score.*`、`project.export*`、`music.export-midi`                                       |
| Runtime   | `host.shutdown`、`host.info`、`audio.probe`、`audio.probe-channels`、`audio.driver.*`                                                     |
| Runtime   | ドラッグ中の一時値、`midi.listening.*`、`midi.send`、`midi.target.set`                                                                    |
| Runtime   | `plugin.scan*`、`plugin.editor.open`、`plugin.audition.open`、`plugin.state.*`                                                            |
| Runtime   | `rig.list` 以外の `rig.*`、`record.start`、`render.*`、`analysis.measure`、`analysis.levels`                                              |

ほかは `Allowed` とする。録音済みの素材の整理と、音声エンジンの起動のやり直しは、`app` で使うので通す。

2 つの命令は引数で分ける。`analysis.inspect` は波形の表示に使うので、`path` がないときだけ通す。`project.rebuild-score` はリンク済みの Score からの作り直しに使うので、`path` と `bindings` がないときだけ通す。`effect.add` の `pluginPath` は登録済みのプラグインを指す値なので通し、登録の有無は Host が確かめる。

`app` に出す操作（3.4 節）と、この表は対になる。画面で隠すのは使いやすさのため、ここで拒むのは守りのためであり、片方だけでは足りない。

---

## 7. 変更する範囲

### 7.1 除くもの

端末のために音をファイルへ書き出し、配り、鳴らす仕組みをすべて除く。

- **Host**: 命令 `audition.render`、`AuditionRenderParams`、`HostState::audition_renders`、`AuditionExtent`、`AuditionRenderTarget`、`AuditionRenderGuard`、`AuditionRenderClaim`。`host/audition.rs` と `render/audition.rs` は `audition.start` に必要な形に戻す
- **CLI と MCP**: `audition render`、`mcp/tools.rs` の `audition.render`
- **`riffra web`**: `web/audition.rs`、`/api/auditions/{job_id}/audio`
- **`native` と `session`**: `NativeApi.renderAudition`、`auditionAudioUrl`、`session/commands/audition-files.ts`、`session/until.ts`。`until` は残る利用者が `waitForJob` だけになるので `jobs.ts` の中に戻し、`signal` 引数を除く
- **画面**: `src/companion/` の `CompanionApp`、`ListenScreen`、`PlaybackBar`、`audition-deck.ts`、`audition-player.ts`、`media-session.ts`、`useCompanionAudition.ts`、`model/audition.ts`、`model/format.ts` の `revisionOptionLabel`
- **引数**: `useChannelMixValue` と `useMasterGainValue` の `preview`
- **テストと文書**: 上のものだけを確かめるテスト。`docs/` と `SKILL.md` の、試聴ファイルと `audition render` の説明
- **設計書**: `design/companion.md`

`audition.start` が、そのまま差し替えて鳴らせない版を PC の中で書き出す処理は残す。Desktop の聴き比べが使っている処理であり、端末へファイルを配るものではない。

除いた後、`audition.render`・`renderAudition`・`companion` を検索し、どこにも残っていないことを確かめる。

### 7.2 名前を変えるもの

| 変更前                                            | 変更後                          |
| ------------------------------------------------- | ------------------------------- |
| `src/companion/`                                  | `src/mobile/`                   |
| `companion.html`                                  | `web.html`                      |
| `vite.companion.config.ts`                        | `vite.web.config.ts`            |
| `public-companion/`                               | `public-web/`                   |
| `build/companion/`                                | `build/web/`                    |
| `build:companion`                                 | `build:web`                     |
| `resources/companion`（`tauri.conf.json` を含む） | `resources/web`                 |
| `stageCompanionResources()`                       | `stageWebResources()`           |
| `companion_root()`、`RIFFRA_COMPANION_ROOT`       | `web_root()`、`RIFFRA_WEB_ROOT` |

`knip.json`、`tsconfig.node.json`、`eslint.config.js`、`apps/cli` のコメントと引数の説明、`tests/web_gateway.rs`、エラー文言も合わせる。

`SoundSheet`、`MixScreen` の音量の部品、`VersionsScreen` の変更点の表示、`TopBar` の曲の一覧は、4 章の形に作り直して `mobile` に移す。

### 7.3 ドキュメント

| 文書                                 | 反映すること                                                           |
| ------------------------------------ | ---------------------------------------------------------------------- |
| `docs/architecture.md`               | 1.2 節の構成、`web` と `mobile` の層                                   |
| `docs/audio-engine.md`               | `OutputTap`、消音と一時停止の規則                                      |
| `docs/ipc.md`                        | `output` 接続、`/api/output`、再生位置の合わせ方、公開する命令の決め方 |
| `docs/ui-ux.md`                      | スマホ用の画面、画面の切り替え、テーマの選択                           |
| `README.md`、`AGENTS.md`、`SKILL.md` | 使い始め方、層の説明、テーマの使い方                                   |

---

## 8. 実装の順序

全体を 1 つの変更として仕上げる。

1. **音を端末まで通す。** 2.2〜2.7 節を作り、再生ボタンだけの画面で 9.2 節の「音」を実機で確かめる。画面を消したときの挙動や回線の揺れは、作る前には分からない。条件を満たせなければ、画面を作る前に 2.7 節の値か方式を見直す
2. 再生位置を音に合わせる（2.8〜2.10 節）
3. 書き出しの仕組みを除く（7.1 節）
4. 画面の切り替えと、PC の前でだけ使う操作（3 章、6.3 節）
5. Showcase テーマの一覧と選択（5 章）
6. スマホ用の画面（4 章）
7. ドキュメント（7.3 節）

---

## 9. 確かめ方

### 9.1 自動テスト

| 対象                                                 | 確かめること                                                                                                                           |
| ---------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------- |
| `tests/device/OutputTapTest.cpp`                     | 写しが出力と一致する。消音しても写しには音がある。空きがなければ捨てて戻る。読んだ位置の時計が合う                                     |
| `tests/protocol/AudioProtocolTest.cpp`               | 出力ブロックが古い順に捨てられ、`control` を遅らせない                                                                                 |
| `riffra-engine` `recovery.rs`                        | 再起動後、緊急ミュートの復元より前に `openOutputTap` が送られる                                                                        |
| `riffra-runtime` `host/output.rs`                    | 消音した聴き手が離れると、一時停止してから消音が解ける。置き換えられた聴き手が離れても何もしない。置き換えに失敗しても、消音が残らない |
| `apps/cli/tests/web_gateway.rs`                      | 音の塊がそのまま届く。`ComputerOnly` の命令が拒まれる                                                                                  |
| `playout-buffer.test.ts`                             | 時計が 0.1% ずれたまま 30 分ぶん進めても、残量が範囲に収まる。不足と過多から戻る                                                       |
| `heard-transport.test.ts`                            | 状態が、その音を鳴らし終えるまで伝わらない。位置を動かした後、移動前の状態が伝わらない。時計の世代が変わっても止まらない               |
| `listening.test.ts`                                  | 停止中の `Play` は、つながるまで `transport.play` を送らない。つなげなければ送らない                                                   |
| `apps/desktop` の `app` をブラウザの条件で開くテスト | 起動時とトラックの選択時に、`ComputerOnly` の命令を送らない                                                                            |
| `screen-switch.test.tsx`                             | 画面を切り替えても `session` が作り直されず、選択が保存される                                                                          |
| `visual-renderer` のテーマ共通テスト                 | 一覧のすべてのテーマが 5.3 節を満たす                                                                                                  |

### 9.2 実機

| 分類     | 操作                                              | 合格の条件                                                  |
| -------- | ------------------------------------------------- | ----------------------------------------------------------- |
| 音       | 自宅の Wi-Fi で 30 分聴く                         | 途切れが 1 分に 1 回未満                                    |
| 音       | 携帯回線で 10 分聴く                              | 途切れが 1 分に 2 回未満                                    |
| 音       | 停止中に先頭から再生する                          | 曲の頭が欠けない。PC から音が出ない                         |
| 音       | 音量を変える                                      | 指を離してから 0.5 秒以内に音が変わる                       |
| 音       | 消音したまま機内モードにする                      | 15 秒以内に Host が一時停止し、PC から音が出ない            |
| 音       | 再生中に画面を消す                                | 鳴り続けるか、切れて Host が一時停止する。PC から音が出ない |
| 見た目   | Showcase を縦と横で再生する                       | 音と光のずれが分からない。はみ出しと重なりがない            |
| 見た目   | 30 トラックの曲で Edit を動かす                   | 指の動きに遅れず付いてくる                                  |
| 切り替え | 再生中に `Desktop view` と `Mobile view` を行き来 | 音が途切れない                                              |
| 併用     | 聴いている間に Desktop アプリを開き、閉じる       | `riffra serve` の Host なら音が続く                         |

---

## 10. 広げるときに変わる場所

| 広げること                   | 変わる場所                                                      | 変わらない場所          |
| ---------------------------- | --------------------------------------------------------------- | ----------------------- |
| Showcase テーマを足す        | `themes/<id>/` と一覧の 1 行                                    | 画面、`session`、Host   |
| 携帯回線のために音を圧縮する | `riffra web` の `output.rs` と、ブラウザの `web-host-output.ts` | C++、Host、画面         |
| 音の届け方を WebRTC に変える | 同上                                                            | C++、Host、画面         |
| 2 台以上で同時に聴く         | `host/output.rs` の聴き手の持ち方と、消音の決め方               | C++、`riffra web`、画面 |
| タブレット用の画面を足す     | `ScreenSwitch` と新しい画面の層                                 | 音、`session`、Host     |

これらのための設定・引数・空のインターフェースは、必要になるまで置かない。
