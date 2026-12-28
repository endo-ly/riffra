# Riffra データモデル

Riffra の制作状態を構成するエンティティと、保存・読み込み・編集で守られる正準化の契約を定める。システム全体の構造は [architecture.md](architecture.md)、境界プロトコルは [ipc.md](ipc.md)、音声実行の設計は [audio-engine.md](audio-engine.md) を参照。

## 目次

- [1. 全体像と正本](#1-全体像と正本)
- [2. Project とセッション](#2-project-とセッション)
- [3. アレンジ](#3-アレンジ)
- [4. 録音](#4-録音)
- [5. 素材(Asset)](#5-素材asset)
- [6. 音源・エフェクト・リグ](#6-音源エフェクトリグ)
- [7. バックグラウンドジョブ](#7-バックグラウンドジョブ)
- [8. 文書の版と識別子](#8-文書の版と識別子)

---

## 1. 全体像と正本

制作状態の正本は Rust が所有する。TypeScript には表示・編集用の型を生成し、C++ には音声実行に必要な投影だけを渡すことで、各層が同じ正準状態を参照する。

```mermaid
flowchart TD
    PC[Project container] --> HI[履歴]
    HI --> RV[版]
    RV --> CS[CreativeSession]
    PC --> WS[作業状態]
    CS --> SE[SessionSettings]
    CS --> AR[Arrangement]
    AR --> TR[Track]
    AR --> MX[Mixer]
    MX --> MB[MixBus]
    MX --> SN[Send]
    MX --> SC[SidechainSend]
    AR --> AC[AudioClip]
    AR --> MC[MidiClip]
    AR --> AU[AutomationLane]
    AR --> RS[RecordingSessionRecord]
    RS --> RP[RecordingPassRecord]
    RP --> RT[RecordingTakeRecord]
    TR --> TI[TrackInstrument]
    TR --> ED[EffectDevice]
    MB --> ED
    MX -->|Master| ED
    AC -->|asset_id| AS[Asset]
    RT -->|raw / processed| AS
    HS[Host] --> RG[Rig]
    RG --> ED
```

---

## 2. Project とセッション

### 2.1 Project の保存単位

Project は DataRoot 配下の `projects/<project-id>/` に保存する制作単位である。

| 項目                | 契約                                                                                                         |
| ------------------- | ------------------------------------------------------------------------------------------------------------ |
| `ProjectId`         | 小文字 UUID のディレクトリ名として管理し、`CreativeSession` の識別子(`session_id`)とは独立させる             |
| `ProjectState`      | 現在の Active Project と全 Project の一覧(`ProjectSummary`)を保持し、読込失敗した Project もエラー付きで残す |
| 削除対象            | 非アクティブな Project に限り、`history.json`・`work.json`・`revisions/`・`blobs/`・`cache/` を削除する      |
| 可搬形式(`.riffra`) | 曲の中身と作業状態をまとめたパッケージであり、DataRoot へ Import することで新しい Project として開ける       |
| 書き出し成果物      | レンダリング結果は DataRoot 共有の `renders/` に置き、Project の正準状態やパッケージとは分離する             |

### 2.2 曲の中身と作業状態

制作状態は、確定のたびに履歴へ積む「曲の中身(`CreativeSession`)」と、確認・録音用の現在値である「作業状態(`WorkState`)」の 2 層に分ける。音楽作品としての変更履歴と、再生環境や確認用の一時設定が互いに干渉しないようにするためである。

| エンティティ          | 役割                                                                                                                       |
| --------------------- | -------------------------------------------------------------------------------------------------------------------------- |
| `CreativeSession`     | 曲の中身。確定のたびに版として履歴に積まれる正準モデル                                                                     |
| `SessionSettings`     | マスターゲインと Mixdown 設定を保持するセッション全体の設定                                                                |
| `ScoreSource`         | リンク先 Score YAML のパス・本文控え・楽器定義パス・解決済み指紋。編集対象はリンク先の外部ファイルである                   |
| 版(`Revision`)        | 曲の中身の 1 状態。Project 内の一意な番号、変更主体(人・Agent・Score)、確定命令、単調増加の更新時刻(`updated_at_ms`)を持つ |
| 履歴(`History`)       | 最大 200 版を保つ 1 本の直線。現在の版と、リンクした `score.yaml` に一致した版(score base)を指す                           |
| 作業状態(`WorkState`) | ミュート・ソロ・録音待機・モニター・入力・色、ループ・パンチ・マーカー、メトロノーム・カウントイン、書き出し条件を保持     |

履歴は常に 1 本の直線で管理する。Undo と Redo は直線上の移動であり、Undo 後の新規確定で Redo 側の版は直線から外れる。過去の版へ戻す操作も、その内容を新しい版として先頭へ積む。内容が変わらない確定では履歴と `updated_at_ms` を動かさず元の値を維持する。

### 2.3 Score とのリンク

`score.yaml` にリンクした Project では、最後に一致した版(score base)を基準にして手編集と Score を共存させる。リンク中も GUI・CLI・MCP からの編集をすべて受理し、Score の管轄範囲が変わった状態を未反映として扱う。

Host は `score.yaml` と、それが参照する音源定義・プラグイン状態・音声ファイルの変更を検知し、自動で Project へ反映する。未反映の手編集があるあいだは、自動取り込みを保留して通知する。

書き出しは、ファイルの変更を反映し終えた版を対象にする。反映できないときは書き出しを拒否し、明示の指定があるときだけ、反映できなかった理由を警告に残して今の曲を書き出す。未反映の手編集があるときは手編集を含む今の曲を書き出し、保留中のファイルの変更は含まないことを警告する。

未反映の変更は `history diff` で差分を確認し、`score.yaml` を更新したうえで `project rebuild-score` により再統合する。Riffra 側から `score.yaml` へ書き戻す操作は `project restore-score` に限定し、実行時に現在の版を新しい score base として記録する。

---

## 3. アレンジ

`Arrangement` は時間軸・トラック・クリップ・ミキサー・オートメーション・編集補助・録音レコード群を束ねる曲の中身の本体である。編集のたびに `revision` が単調増加し、音声エンジンの実行投影を識別する。

### 3.1 時間と編集補助

時間の基本単位は `TimelineTick` であり、1 拍を PPQ で分割する。`ProjectTimebase` が PPQ と Tick 0 から始まるテンポ・拍子変更点の列を持ち、再生・編集・録音・レンダーが同じ時間変換を共有する。

| 項目             | 契約                                                                                                               |
| ---------------- | ------------------------------------------------------------------------------------------------------------------ |
| PPQ              | `1..=1,073,741,823` の整数(新規プロジェクトの既定値は `960`)                                                       |
| テンポ・拍子     | BPM は正の有限値、拍子の分母は `1/2/4/8/16/32`・分子は正の整数。変更点は重複のない Tick 昇順で並ぶ                 |
| 音楽操作値       | 小節・拍(`MusicalPosition`)、有理数長(`MusicalDuration`)、音名(`MusicalPitch`)を境界で Tick と MIDI 音高へ変換する |
| `Marker`         | 作業状態に持つルーラー上の名前付き位置情報                                                                         |
| `TimelineRegion` | `end_tick > start_tick` を満たす名前付き時間範囲(重複・入れ子・同名を許容)                                         |
| `HarmonyEvent`   | `end_tick > start_tick` を満たす和声コンテキスト(重複・入れ子・空白を許容、最大 16,384 件)                         |
| `HarmonyChord`   | コード記号や構成音集合を解決した和声情報(名称・任意の root / bass・オクターブなしの音集合)                         |

### 3.2 トラックとクリップ

`Track` は Audio と Instrument の 2 種に分かれ、ゲイン・パン・Pan Law・External Audio 入力元・音源・エフェクト列・主出力先 Group を持つ。クリップは素材を直接書き換えず、参照範囲と配置を非破壊で保持する。

| 項目                     | 契約                                                                                                            |
| ------------------------ | --------------------------------------------------------------------------------------------------------------- |
| `AudioClip`              | `asset_id`・`source_range`・`timeline_duration`・ゲイン・パン・フェード・ループ・ミュート・録音テイク関連を保持 |
| `MidiClip`               | `MidiNote`・`MidiEvent`・`InstrumentControlEvent` を各最大 200,000 件保持する(`asset_id` は任意)                |
| 要素の境界               | ノートは終端がクリップ長以下、MIDI イベントはクリップ終端未満、音源制御イベントは終端を含む範囲に収める         |
| `InstrumentControlEvent` | Sustain・Pitch Bend・Mod Wheel・Aftertouch・Parameter Change をクリップ相対 Tick・ID・定義順とともに保持        |
| フェード                 | `fade_in` と `fade_out` はクリップのタイムライン持続時間以下にクランプする                                      |
| 部分更新(`Patch`)        | `AudioClipPatch` / `MidiClipPatch` により、指定したフィールドだけを更新する                                     |
| External Audio / Pan Law | 複数 Track から Instrument への音声入力を許容し、Pan Law は `equalPower` と `unityCenterStereo` を用途で選ぶ    |

### 3.3 ミキサーと Mixdown

ミキサーは Master のエフェクト列、Group バス、Return バス、Track から Return への並列 Send、Track から Effect Device への SidechainSend を管理する。Group は Track の主出力先(未指定時は Master)、Return は並列 Send の宛先として役割を分ける。

| 項目               | 契約                                                                                                                                                                           |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| 音量・パンの値域   | Master は `-90.0..=0.0` dB、クリップ・Track・Bus・Send は `-90.0..=24.0` dB、Pan は `-1.0..=1.0` の有限値とする                                                                |
| 経路と一意性       | Send は既存 Track から既存 Return への 1 対 1 経路とし、SidechainSend も同一の送信元 Track と宛先 Device の組を 1 つに限る                                                     |
| 非循環グラフ       | External Audio と SidechainSend は循環を持たない有向グラフ(DAG)を構成し、送信元と宛先には異なるトラックを指定する                                                              |
| SidechainSend 宛先 | 内蔵エフェクトは補助入力対応のもの(`compressor` の `clean` と `gate`)に限り、VST3 は実行時に補助入力能力を検証する                                                             |
| 削除と複製の整合   | 削除時は依存する Send・AutomationLane・SidechainSend を整理し、使用中 Bus の削除は参照元を示して拒否する。Track 複製時は接続と Lane を新 ID へ付け替える                       |
| Mixdown と書き出し | 楽曲終端・フェード・Loudness 目標(`mastering`)は曲の中身に持ち、Tail・Sample Rate・Block Size は作業状態に持つ。`mastering` は完成音の測定値と比べる値で、書き出す音を変えない |

曲の終わりは楽曲終端設定とクリップ終端の遅い方とする。全体の書き出しはそこへ Tail を加えた位置まで続き、最終 Mix のフェードもその位置で終わる。

### 3.4 オートメーション

`AutomationLane` は独立した ID、対象、補間方式(`linear` / `step`)、Point 列を保持する。Score 由来の Lane は再構築時の照合用に `mix.automation` の対象識別子も併せ持つ。

| 項目             | 契約                                                                                                        |
| ---------------- | ----------------------------------------------------------------------------------------------------------- |
| 対象             | `trackMix` / `busMix` / `masterGain` / `sendLevel` / `sidechainSendLevel` / `deviceParameter` のいずれか    |
| 同一対象の制約   | 実在する対象のみを参照し、同一対象につき Lane は 1 本とする。空の Point 列による更新は Lane 削除として扱う  |
| 値の表現と値域   | Gain 系は Track・Bus・Send が `-90..24` dB、Master が `-90..0` dB、Pan は `-1..1`、Device は正規化値 `0..1` |
| 内蔵エフェクト   | カタログ上の automatable なパラメータに限り、離散値と真偽値は `step` 補間を使う                             |
| Point と件数上限 | Point は重複のない絶対 Tick 昇順で並び、Lane 数・各 Lane 内の Point 数は各最大 16,384 件とする              |

---

## 4. 録音

録音は試行グループ(`RecordingSessionRecord`)、録音範囲を通過したパス(`RecordingPassRecord`)、トラック単位の成果物(`RecordingTakeRecord`)の 3 階層で記録する。

| エンティティ         | 役割                                                                                                        |
| -------------------- | ----------------------------------------------------------------------------------------------------------- |
| `AudioTakeVariant`   | `raw` / `processed` の選択。欠落時は利用可能な側(`preferred_audio_source`)を返す                            |
| `RecordingCapture`   | 録音工程の状態(`recording → completing → completed \| recoverable \| failed`)と開始時のセッション文脈を管理 |
| `DropoutInformation` | 書き込み数・欠落ブロック・欠落サンプル・ドロップアウト区間を raw / processed 別で記録                       |
| `RecordingAsset`     | Inbox マニフェストから組み立てる UI 向けの復旧・閲覧用モデル                                                |
| カウントイン         | 作業状態に `0..=8` 拍の範囲で保持する                                                                       |

録音ディレクトリ(`recordings/inbox|archive|library/<take>/`)は復旧用記録として扱い、再生と編集にはキャプチャ完了時に登録された正準 Asset を使う。Processed Variant を再現できない場合でも Raw のみで完成テイクとして登録し、理由をマニフェストへ残す。

`AudioClip.take_variant` は参照音源と同時にエフェクト適用位置を決定する。`raw` は現在の Track Effect Chain を通り、`processed` は録音時の処理済み音源として Track Effect Chain をバイパスする。

---

## 5. 素材(Asset)

`Asset` は制作に使う不変の音声・MIDI 素材であり、`asset:<UUIDv7>` 形式の `AssetId` でプロセスを跨いで一意に識別する。

| 項目           | 契約                                                                                                                      |
| -------------- | ------------------------------------------------------------------------------------------------------------------------- |
| `Asset`        | `id`・`kind`(`audio` / `midi`)・`content_location`・更新時刻・`Provenance`・管理メタデータ(tag / note / favorite)を持つ   |
| `Provenance`   | 生成操作(`recorded` / `processed` / `rendered` / `imported`)・消費した元素材 ID・パラメータを記録する                     |
| 不変性と更新   | 生成済みコンテンツは不変とし、加工時は `register` または `derive` で新規 Asset を発行する。更新対象は管理メタデータに限る |
| 参照整合と欠落 | 新規に追加する Asset ID は登録済みを必須とする。過去の版だけが参照する素材は欠落として扱い、Project の読み込みは継続する  |
| 照会の区別     | 未登録・実体ファイル欠落(欠落依存として表示)と、索引や保存情報の破損(操作失敗として報告)を区別する                        |

---

## 6. 音源・エフェクト・リグ

Instrument Track の音源は `TrackInstrument`、Track・Bus・Master・リグが所有するエフェクト列の要素は `EffectDevice` で表す。どちらも内蔵(`internal`)と VST3(`vst3`)を統一的な `source` として扱い、エフェクト列の追加・削除・並べ替え・Bypass・状態保存には共通のドメイン規則を適用する。

| 項目                 | 契約                                                                                                                                              |
| -------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| 内蔵音源             | 同梱プリセットの識別子と定義本文だけで完結し、外部パスへ依存しない                                                                                |
| 内蔵エフェクト       | カタログ種別(`InternalEffectType`)と安定パラメータ ID から物理値への対応を持つ。モード付きはモード単位で別カタログとなる                          |
| 内蔵パラメータの保護 | 離散値はラベル文字列で保存し、カタログの ID・型・範囲・ラベルに一致する値だけを受理する。モード変更時は存在しないパラメータを指す Lane を拒否する |
| VST3 プラグイン      | 非空の `path`、`pluginIdentifier`、`0.0..=1.0` にクランプされたパラメータ値、最大 4,000,000 文字の状態データを持つ                                |
| エフェクト数の上限   | 1 チャンネルあたり最大 256 件とする                                                                                                               |
| 移調と音域           | MIDI Clip の元データを保ったまま再生・録音時に適用し、Keyswitch Note は元の音高を維持する                                                         |

### 6.1 リグ

リグは Project から独立してオーディオ入力を即時モニタリング・処理するための Host 所有状態であり、オーディオ入力とエフェクト列だけを持つ。`CreativeSession` の外に置くことで、曲の履歴・Undo / Redo・Project のマスター処理から独立させる。

同時に有効化できるリグは 1 つであり、DataRoot 直下の `rigs/rig-<uuid>.json` へ個別に保存する。最後に鳴らしたリグの ID は `rigs/state.json` に保持する。

---

## 7. バックグラウンドジョブ

| エンティティ          | 役割                                                                                       |
| --------------------- | ------------------------------------------------------------------------------------------ |
| `JobKind`             | ジョブ種別と結果ペイロードの型を決定する判別子                                             |
| `JobState`            | `queued → running → cancelling → cancelled \| completed \| failed`。終端状態は不可逆とする |
| `BackgroundJobStatus` | `JobKind` に応じた結果形状を持つ境界向けステータス表現                                     |

---

## 8. 文書の版と識別子

永続化文書は `{"schemaVersion": 6, ...}` の形式をとり、読み込み時は現行バージョンのみを受理し、保存時は常に現行バージョンで出力する。

| 項目            | 契約                                                                                                                                                                                                    |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| スキーマ検証    | 定義済みキーだけを受理し、省略可能な初期値と未指定の Mixer(空構成)・主出力先(Master)だけを補完する                                                                                                      |
| 文書の分離      | 版の文書(`revisions/`)は書き出し後不変とし、作業状態(`work.json`)と履歴索引(`history.json`)は別文書で管理する                                                                                           |
| 破損時の復旧    | 履歴索引が読めない場合は版の文書から再構築し、最新版の破損時は古い版へ遡って復旧した旨を通知する                                                                                                        |
| DataRoot 構成   | `workspace.json` と `projects/` を中心とするレイアウトを保持する                                                                                                                                        |
| エンティティ ID | Track・Clip・Device・Send・SidechainSend・Take・RecordingSession・AutomationLane の各 ID は空文字と制御文字を排除した文字列とする                                                                       |
| Score 由来 ID   | 楽器トラックは `score:track:<id>`(複数レーン時はゲイン昇順で `:<n>`)、音源は `score:device:<id>:source`、エフェクトは `score:device:<owner>:effect:<id>` とし、前の版に対応する要素は既存 ID を引き継ぐ |
