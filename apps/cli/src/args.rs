use clap::{Args, Parser, Subcommand};
use riffra_api::client;
use riffra_api::output::PluginStateValue;
use riffra_api::params::*;
use riffra_api::{
    CanonicalCommand as Canonical, CommandDecodeError, ControlCommand, ProjectCommand as Project,
    RuntimeCommand as Runtime, decode_params,
};
use riffra_core::application::{SessionInspectionQuery, SessionSettingsPatch};
use riffra_core::{
    AudioClipPatch, ClipId, DeviceId, FrameRange, MidiClipPatch, MusicalPosition, PhrasePattern,
    PhrasePlacement, RecordingSessionId, RenderMode, SendId, SidechainSendId, TimelineTick,
    TrackId,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::path::PathBuf;

fn revision_ref(value: &str) -> Result<RevisionRef, String> {
    match value {
        "head" => Ok(RevisionRef::Named(NamedRevision::Head)),
        "score-base" => Ok(RevisionRef::Named(NamedRevision::ScoreBase)),
        "previous" => Ok(RevisionRef::Named(NamedRevision::Previous)),
        _ => value.parse().map(RevisionRef::Number).map_err(|_| {
            format!("`{value}` is not a revision number, `head`, `score-base`, or `previous`")
        }),
    }
}

fn musical_position(value: &str) -> Result<MusicalPosition, String> {
    value
        .parse()
        .map_err(|error| format!("`{value}` is not a musical position ({error})"))
}

fn finite_f64(value: &str) -> Result<f64, String> {
    let parsed: f64 = value
        .parse()
        .map_err(|error| format!("`{value}` is not a number ({error})"))?;
    if !parsed.is_finite() {
        return Err(format!("`{value}` is not a finite number"));
    }
    Ok(parsed)
}

#[derive(Debug, Parser)]
#[command(
    name = "riffra",
    version,
    about = "Edit a Riffra project from the command line and control a running Riffra Host",
    long_about = "Edit a Riffra project from the command line and control a running Riffra Host.\n\n\
Relative filesystem paths, including paths in JSON input, use the CLI working directory."
)]
pub struct Cli {
    /// Data root to edit directly or to serve; incompatible with --attach.
    #[arg(long, global = true, display_order = 900)]
    pub data_root: Option<PathBuf>,
    /// Host instance id from `host list`, when more than one Host is running.
    #[arg(long, global = true, display_order = 902, value_name = "INSTANCE_ID")]
    pub host: Option<String>,
    /// Read JSON Lines requests from stdin and write one JSON response per request; cannot be combined with a one-shot command.
    #[arg(long)]
    pub interactive: bool,
    /// Run the command on the running Riffra Host, such as the open Desktop app.
    #[arg(long, global = true, display_order = 901)]
    pub attach: bool,
    #[command(subcommand)]
    pub command: Option<CliCommand>,
}

#[derive(Debug, Subcommand)]
pub enum CliCommand {
    /// Start one foreground live Host and publish its local control endpoint.
    ///
    /// Runs the process modes of the Riffra Host and cannot be combined with --attach or --interactive.
    /// Requires --data-root.
    Serve(ServeArgs),
    /// Expose a running Riffra Host through the Model Context Protocol over stdio.
    ///
    /// Discovers the Host through the current-user registry and writes logs only to stderr.
    Mcp,
    /// Expose a running Riffra Host to the Companion over HTTP and WebSocket on 127.0.0.1.
    ///
    /// Requires a running Host and Tailscale Serve in front of the loopback listener.
    Web(WebArgs),
    /// Discover, inspect, and shut down running Riffra Host instances.
    Host {
        #[command(subcommand)]
        command: HostCommand,
    },
    /// Read and update session-level project state.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
    /// Inspect the revision history, restore a revision, or undo and redo changes.
    History {
        #[command(subcommand)]
        command: HistoryCommand,
    },
    /// Create and manage Tracks, their mix state, and their input routes.
    Track {
        #[command(subcommand)]
        command: TrackCommand,
    },
    /// Inspect and edit Group, Return, and Send routing.
    Mixer {
        #[command(subcommand)]
        command: MixerCommand,
    },
    /// Edit notes, clips, regions, harmony, and phrases in musical coordinates such as bar:beat positions and note names.
    ///
    /// Use this command group for arrangement-absolute musical notation. Use clip midi note for raw MIDI pitch and
    /// Clip-relative tick editing, and clip midi for raw-tick MIDI Clip placement.
    Music {
        #[command(subcommand)]
        command: MusicCommand,
    },
    /// Create and edit Audio and MIDI Clips, or remove and paste them as a group.
    Clip {
        #[command(subcommand)]
        command: ClipCommand,
    },
    /// Edit timeline automation for mixer controls and VST3 parameters.
    Automation {
        #[command(subcommand)]
        command: AutomationCommand,
    },
    /// Import, preview, search, and update Assets.
    Asset {
        #[command(subcommand)]
        command: AssetCommand,
    },
    /// Validate or inspect a Score YAML file without changing any Project.
    Score {
        #[command(subcommand)]
        command: ScoreCommand,
    },
    /// List, create, open, rename, export, and import projects.
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Manage Instruments and their definitions, or assign VST3 instruments to Tracks.
    ///
    /// Use `instrument vst3 set` to configure a VST3 instrument plugin.
    Instrument {
        #[command(subcommand)]
        command: InstrumentCommand,
    },
    /// Insert, remove, and reorder effects on Tracks, Buses, and Master.
    Effect {
        #[command(subcommand)]
        command: EffectCommand,
    },
    /// Bypass devices and read or write device parameters.
    Device {
        #[command(subcommand)]
        command: DeviceCommand,
    },
    /// Control transport playback: play, stop, return to start, and seek.
    Transport {
        #[command(subcommand)]
        command: TransportCommand,
    },
    /// Hear a revision of the active Project without committing it; requires a running Riffra Host accessed with --attach.
    Audition {
        #[command(subcommand)]
        command: AuditionCommand,
    },
    /// Send live MIDI bytes to a Track and panic stuck notes.
    Midi {
        #[command(subcommand)]
        command: LiveMidiCommand,
    },
    /// Inspect and configure the live audio engine: status, device probes, diagnostics, driver selection, and recovery.
    ///
    /// For playing back an imported Asset sample, use `asset preview` instead.
    Audio {
        #[command(subcommand)]
        command: AudioCommand,
    },
    /// Start, stop, and manage recording takes.
    Record {
        #[command(subcommand)]
        command: RecordCommand,
    },
    /// Measure levels and loudness of Renders and WAV files.
    Analysis {
        #[command(subcommand)]
        command: AnalysisCommand,
    },
    /// Discover VST3 plugins and manage plugin presets and state.
    ///
    /// For built-in and User Instruments defined by Sonalloy definitions, use `instrument` instead.
    Plugin {
        #[command(subcommand)]
        command: PluginCommand,
    },
    /// List missing Assets and plugins, then relink, disable, or replace them.
    Missing {
        #[command(subcommand)]
        command: MissingCommand,
    },
    /// Render the mix, Track stems, and Bus outputs to WAV, and remix rendered stems.
    Render {
        #[command(subcommand)]
        command: RenderCommand,
    },
    /// Inspect, cancel, and wait for background Jobs.
    Job {
        #[command(subcommand)]
        command: JobCommand,
    },
}

#[derive(Clone, Debug, Args)]
pub struct WebArgs {
    /// Origin the browser uses to reach `riffra web`; https, or http for localhost.
    #[arg(long, value_name = "URL")]
    pub origin: crate::web::WebOrigin,
    /// Tailscale login allowed to use the Companion; repeat for several.
    #[arg(long = "allow-user", required = true, value_name = "LOGIN")]
    pub allow_user: Vec<String>,
    /// Port to listen on at 127.0.0.1.
    #[arg(long, default_value_t = 4820)]
    pub port: u16,
}

#[derive(Clone, Debug, Args)]
pub struct ServeArgs {
    /// Keep native audio, MIDI, and external plugin processes offline; playback, recording, device probes, plugin scans, and live previews are rejected while Safe Mode is active.
    #[arg(long)]
    pub safe_mode: bool,
    /// Shut down gracefully when the client process with this PID exits.
    #[arg(long, value_name = "PID")]
    pub managed_by_client_pid: Option<u32>,
}

#[derive(Debug, Subcommand)]
pub enum HostCommand {
    /// List running Riffra Host instances with their ids, process ids, and data roots; handled locally by the CLI.
    List,
    /// Report the running Host status; requires a running Riffra Host accessed with --attach.
    Status,
    /// Shut down the running Riffra Host; requires --attach.
    Shutdown,
}

#[derive(Debug, Subcommand)]
pub enum SessionCommand {
    /// Return the full session snapshot including all Tracks, Clips, and Notes.
    ///
    /// Prefer `session inspect` when only the structure and current sequence are needed; get returns
    /// heavyweight Note and recording detail.
    Get,
    /// Return a structural summary of the project, optionally filtered by musical range or Track.
    Inspect(SessionInspectArgs),
    /// Apply a batch of operations from a JSON Lines file as one atomic mutation.
    ///
    /// Each operation holds `command`, `params`, and an optional `bind`; requestId is not an operation field.
    ///
    /// Operations run in order, and the project changes only if all succeed.
    /// Later operations can reference Tracks and Clips created earlier in the batch.
    ///
    /// Batch operations may resolve `trackName` instead of `trackId`, and `clipName` instead of
    /// `clipId`. Specifying both forms fails. Zero matches or multiple matches fail. `clipName`
    /// also requires `trackId` or `trackName` and resolves only within that Track.
    /// An operation that creates exactly one device may bind its ID with `bind`; later device ID
    /// fields can use `@name`. Device parameter changes in a batch use normalized `value`.
    ///
    /// Only these commands may appear in a batch: session.settings.update; track.add, track.update,
    /// track.remove, track.duplicate, track.reorder, track.audio-input.set, track.audio-input.clear,
    /// track.midi-input.set, track.midi-input.clear, track.external-audio-input.set,
    /// track.external-audio-input.clear; clip.audio.update, clip.audio.move,
    /// clip.audio.trim, clip.audio.split, clip.audio.duplicate, clip.audio.crossfade;
    /// clip.midi.create, clip.midi.update, clip.midi.move, clip.midi.trim, clip.midi.split,
    /// clip.midi.duplicate; clip.midi.note.add, clip.midi.note.insert, clip.midi.note.update, clip.midi.note.update-many,
    /// clip.midi.note.remove-many, clip.midi.note.clear, clip.midi.note.quantize,
    /// clip.midi.note.transform, clip.midi.note.duplicate; music.midi-clip.create, music.midi-clip.resize,
    /// music.note.insert, music.note.update, music.note.remove, music.note.transform,
    /// music.harmony.insert, music.harmony.update, music.harmony.remove, music.harmony.realize,
    /// music.phrase.insert, music.region.add, music.region.update, music.region.remove;
    /// clip.remove, clip.paste; music.marker.add, music.marker.update, music.marker.remove; music.timebase.update,
    /// music.timebase.set-map; render.settings.set; clip.midi.instrument-event.add, clip.midi.instrument-event.set,
    /// clip.midi.instrument-event.update, clip.midi.instrument-event.remove; clip.audio.merge, clip.midi.merge;
    /// transport.loop.set, record.punch.set; automation.set, automation.clear; instrument.apply,
    /// instrument.midi.set, instrument.vst3.set, plugin.state.import,
    /// instrument.clear; mixer.bus.add, mixer.bus.update, mixer.bus.remove, mixer.output.set, mixer.send.add, mixer.send.update, mixer.send.remove,
    /// mixer.sidechain.add, mixer.sidechain.update, mixer.sidechain.remove; effect.add, effect.native.set,
    /// effect.remove, effect.reorder; device.bypass, device.parameter.set. instrument.apply accepts `builtin:` and `user:` instruments;
    /// User Instrument assignments create Project-owned package snapshots atomically with the batch.
    ///
    /// plugin.state.import requires exactly one of inline state or stateFile (read by the CLI).
    /// Example: {"command":"plugin.state.import","params":{"owner":{"kind":"track","name":"Drums"},"stateFile":"drums-state.json"}}.
    Apply(SessionApplyArgs),
    /// Read or update session settings such as master gain, loop, and metronome.
    Settings {
        #[command(subcommand)]
        command: SessionSettingsCommand,
    },
}

#[derive(Debug, Args)]
pub struct SessionApplyArgs {
    /// Replace session contents before applying the operations in one commit.
    #[arg(long)]
    pub replace: bool,
    /// UTF-8 JSON Lines file; one operation per non-empty line, each holding `command` and `params`; empty lines are ignored and a file with no operations fails.
    #[arg(long)]
    pub file: PathBuf,
    /// Return the identities allocated by the complete batch in `createdEntityIds`.
    #[arg(long)]
    pub include_created_ids: bool,
}

#[derive(Debug, Args)]
pub struct SessionInspectArgs {
    /// Optional half-open range start on the arrangement as a musical position in bar:beat or bar:beat+fraction notation; must be provided together with --end, and --end must be after --start.
    #[arg(long)]
    pub start: Option<String>,
    /// Optional half-open range end on the arrangement as a musical position in bar:beat or bar:beat+fraction notation; must be provided together with --start, and must be after --start.
    #[arg(long)]
    pub end: Option<String>,
    /// Optional Track id; when set, only that Track is summarized.
    #[arg(long)]
    pub track_id: Option<TrackId>,
}

#[derive(Debug, Subcommand)]
pub enum SessionSettingsCommand {
    /// Update session settings; only the supplied fields change.
    Update(SessionSettingsArgs),
}

#[derive(Debug, Args)]
pub struct SessionSettingsArgs {
    /// Master gain in dB; non-finite values are rejected and the value is clamped to -90..=0.
    #[arg(long, value_parser = finite_f64, allow_hyphen_values = true)]
    pub master_db: Option<f64>,
    /// Enable or disable loop playback.
    #[arg(long)]
    pub loop_enabled: Option<bool>,
    /// Count-in length in beats before recording or playback starts; values above 8 are clamped to 8.
    #[arg(long)]
    pub count_in_beats: Option<u8>,
    /// Enable or disable the metronome click.
    #[arg(long)]
    pub metronome_enabled: Option<bool>,
    /// Metronome click sound: `beep` is a short electronic tone, `wood` a struck woodblock.
    #[arg(long, value_parser = ["beep", "wood"])]
    pub metronome_sound: Option<String>,
    /// Free-form session note stored with the settings.
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// List the revisions of the active Project, its head, and its Score base.
    List,
    /// Show what changed between two revisions, with where each change is written in the Score.
    Diff(HistoryDiffArgs),
    /// Commit one revision again as a new revision without branching the history.
    Restore(HistoryRestoreArgs),
    /// Move the Project back to the previous revision.
    Undo,
    /// Move the Project forward to the next revision.
    Redo,
}

#[derive(Debug, Args)]
pub struct HistoryDiffArgs {
    /// Revision to compare from: a revision number, `head`, `score-base`, or `previous`.
    #[arg(long, value_parser = revision_ref)]
    pub from: RevisionRef,
    /// Revision to compare to: a revision number, `head`, or `score-base`.
    #[arg(long, value_parser = revision_ref)]
    pub to: RevisionRef,
}

#[derive(Debug, Args)]
pub struct HistoryRestoreArgs {
    /// Revision number on the line or the Score base.
    pub revision: u64,
}

#[derive(Debug, Subcommand)]
pub enum TrackCommand {
    /// Connect or disconnect another Track's processed audio as instrument input.
    ExternalAudioInput {
        #[command(subcommand)]
        command: ExternalAudioInputCommand,
    },
    /// List all Tracks with their mix state, inputs, and instrument assignment.
    List,
    /// Add a new audio or instrument Track.
    Add(TrackAddArgs),
    /// Update mix state, naming, monitoring, or color on one Track.
    ///
    /// Gain is specified in dB and clamped to -90..=24; pan is clamped to -1.0..=1.0; non-finite
    /// values are rejected. When any Solo Track exists, every non-solo Track is silent; a Track
    /// that is both muted and solo is silent; clip mute silences only that Clip's output.
    Update(TrackUpdateArgs),
    /// Remove one Track and its Clips and devices.
    Remove(IdArg),
    /// Duplicate one Track together with its Clips and devices under a new identity.
    Duplicate(IdArg),
    /// Move one Track to a new position in the Track list.
    Reorder(ReorderTrackArgs),
    /// Set or clear the physical audio input routed to an audio Track.
    AudioInput {
        #[command(subcommand)]
        command: AudioInputCommand,
    },
    /// Set or clear the MIDI input source and channel filter for an instrument Track.
    MidiInput {
        #[command(subcommand)]
        command: MidiInputCommand,
    },
}

#[derive(Debug, Args)]
pub struct TrackAddArgs {
    /// Display name for the new Track.
    #[arg(long)]
    pub name: String,
    /// Track kind: `audio` for a physical audio input Track, `instrument` for a MIDI-driven instrument Track.
    #[arg(long, value_parser = ["audio", "instrument"])]
    pub kind: String,
}

#[derive(Debug, Args)]
pub struct TrackUpdateArgs {
    /// Id of the Track to update.
    #[arg(long)]
    pub track_id: TrackId,
    /// New display name.
    #[arg(long)]
    pub name: Option<String>,
    /// Track gain in dB; non-finite values are rejected and the value is clamped to -90..=24.
    #[arg(long, value_parser = finite_f64, allow_hyphen_values = true)]
    pub gain_db: Option<f64>,
    /// Track stereo pan; non-finite values are rejected and values are clamped to -1.0 (left) through 1.0 (right).
    #[arg(long, value_parser = finite_f64, allow_hyphen_values = true)]
    pub pan: Option<f64>,
    /// Stereo pan law: equalPower or unityCenterStereo.
    #[arg(long, value_parser = ["equalPower", "unityCenterStereo"])]
    pub pan_law: Option<String>,
    /// Mute or unmute this Track; a muted Track is silent regardless of automation.
    #[arg(long)]
    pub muted: Option<bool>,
    /// Solo or unsolo this Track; when any Track is solo, every non-solo Track is silent, and a Track that is both muted and solo is silent.
    #[arg(long)]
    pub solo: Option<bool>,
    /// Arm or unarm this Track for recording.
    #[arg(long)]
    pub armed: Option<bool>,
    /// Input monitoring mode: `off` never monitors, `auto` monitors while armed, `on` always monitors.
    #[arg(long, value_parser = ["off", "auto", "on"])]
    pub monitoring: Option<String>,
    /// Presentation color; an empty string clears it and returns the Track to automatic coloring.
    #[arg(long)]
    pub color: Option<String>,
}

#[derive(Debug, Args)]
pub struct ReorderTrackArgs {
    /// Id of the Track to move.
    #[arg(long)]
    pub track_id: TrackId,
    /// Zero-based destination index in the Track list.
    #[arg(long)]
    pub target_index: usize,
}

#[derive(Debug, Subcommand)]
pub enum ExternalAudioInputCommand {
    /// Set source Tracks for an instrument requiring External Audio.
    Set {
        /// Consumer Instrument Track ID.
        #[arg(long)]
        track_id: TrackId,
        /// Source Track ID whose processed audio supplies the input.
        #[arg(
            long,
            visible_alias = "source-track-id",
            required = true,
            value_delimiter = ','
        )]
        source_track_ids: Vec<TrackId>,
    },
    /// Disconnect the instrument input; missing required input is diagnosed.
    Clear(IdArg),
}

#[derive(Debug, Subcommand)]
pub enum MixerCommand {
    /// Read all canonical Mixer state.
    Get,
    /// Create, inspect, and edit Group and Return channels.
    Bus {
        #[command(subcommand)]
        command: MixBusCommand,
    },
    /// Create, inspect, and edit parallel Sends.
    Send {
        #[command(subcommand)]
        command: SendCommand,
    },
    /// Create, inspect, and edit Track-to-effect-device sidechain routes.
    ///
    /// A route feeds a Track into an effect's auxiliary input and lowers no level by itself.
    /// Ducking is Track volume automation (`automation`, or `mix.ducking` in a Score).
    Sidechain {
        #[command(subcommand)]
        command: SidechainCommand,
    },
    /// Set a Track main output.
    Output {
        #[command(subcommand)]
        command: MixerOutputCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum MixerOutputCommand {
    /// Set a Track's main output; omit --bus-id to route directly to Master.
    Set {
        /// Track ID whose output or Send is edited.
        #[arg(long)]
        track_id: TrackId,
        /// Group or Return channel ID.
        #[arg(long)]
        bus_id: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum MixBusCommand {
    /// List Group and Return channels.
    List,
    /// Create a channel with neutral mix controls.
    Add {
        /// Display name for the channel.
        #[arg(long)]
        name: String,
        /// Input role: group for Track outputs, return for parallel Sends.
        #[arg(long, value_parser = ["group", "return"])]
        kind: String,
    },
    /// Update name, gainDb, pan, panLaw, muted, or solo from JSON or @file.
    Update {
        /// Group or Return channel ID.
        #[arg(long)]
        bus_id: String,
        /// Partial controls as a JSON object or @file.
        #[arg(long)]
        patch_json: String,
    },
    /// Remove a channel after disconnecting all references.
    Remove {
        /// Group or Return channel ID.
        #[arg(long)]
        bus_id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SendCommand {
    /// List parallel Track-to-Return routes.
    List,
    /// Create an enabled Send; --pre-fader selects the signal before Track Gain and Pan.
    Add {
        /// Track ID whose output or Send is edited.
        #[arg(long)]
        track_id: TrackId,
        /// Destination Return channel ID.
        #[arg(long)]
        return_bus_id: String,
        /// Send level in dB, clamped to -90..=24.
        #[arg(long, value_parser = finite_f64, allow_hyphen_values = true, default_value = "0")]
        level_db: f64,
        /// Take the signal after Track Effects and before Track Gain and Pan.
        #[arg(long)]
        pre_fader: bool,
    },
    /// Update returnBusId, levelDb, position, or enabled from JSON or @file.
    Update {
        /// Send route ID.
        #[arg(long)]
        send_id: SendId,
        /// Partial controls as a JSON object or @file.
        #[arg(long)]
        patch_json: String,
    },
    /// Remove a parallel route.
    Remove {
        /// Send route ID.
        #[arg(long)]
        send_id: SendId,
    },
}

#[derive(Debug, Subcommand)]
pub enum SidechainCommand {
    /// List Track-to-device sidechain routes.
    List,
    /// Create an enabled sidechain route; --pre-fader selects the signal before Track Gain and Pan.
    Add {
        /// Track ID whose signal feeds the target device.
        #[arg(long)]
        source_track_id: TrackId,
        /// Target effect device ID.
        #[arg(long)]
        target_device_id: DeviceId,
        /// Sidechain level in dB, clamped to -90..=24.
        #[arg(long, value_parser = finite_f64, allow_hyphen_values = true, default_value = "0")]
        level_db: f64,
        /// Take the signal after Track Effects and before Track Gain and Pan.
        #[arg(long)]
        pre_fader: bool,
    },
    /// Update targetDeviceId, levelDb, position, or enabled from JSON or @file.
    Update {
        /// Sidechain route ID.
        #[arg(long)]
        sidechain_send_id: SidechainSendId,
        /// Partial controls as a JSON object or @file.
        #[arg(long)]
        patch_json: String,
    },
    /// Remove a sidechain route.
    Remove {
        /// Sidechain route ID.
        #[arg(long)]
        sidechain_send_id: SidechainSendId,
    },
}

#[derive(Debug, Subcommand)]
pub enum MixdownCommand {
    /// Read the current settings.
    Get,
    /// Update settings with a JSON object or @file; omitted fields keep their current values.
    Set {
        /// Settings fields from `render settings get` to change, as inline JSON or @file; `null` clears mastering, sampleRate, or blockSize.
        #[arg(long)]
        settings_json: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum InstrumentEventCommand {
    /// List controls in their canonical definition order.
    List {
        /// MIDI Clip ID containing the controls.
        #[arg(long)]
        clip_id: ClipId,
    },
    /// Add a control from a tagged JSON kind object or @file.
    Add {
        /// MIDI Clip ID containing the controls.
        #[arg(long)]
        clip_id: ClipId,
        /// Clip-relative tick, including the Clip endpoint.
        #[arg(long)]
        tick: u64,
        /// Tagged control kind object, inline JSON or @file.
        #[arg(long)]
        kind_json: String,
    },
    /// Set the complete array of controls from JSON or @file.
    Set {
        /// MIDI Clip ID containing the controls.
        #[arg(long)]
        clip_id: ClipId,
        /// Complete control event array, inline JSON or @file.
        #[arg(long)]
        events_json: String,
    },
    /// Replace one identified control from JSON or @file.
    Update {
        /// MIDI Clip ID containing the controls.
        #[arg(long)]
        clip_id: ClipId,
        /// Complete control event with its existing ID, inline JSON or @file.
        #[arg(long)]
        event_json: String,
    },
    /// Remove an identified control.
    Remove {
        /// MIDI Clip ID containing the controls.
        #[arg(long)]
        clip_id: ClipId,
        /// ID of the control event to remove.
        #[arg(long)]
        event_id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum AudioInputCommand {
    /// Route a physical input channel to an audio Track.
    Set(AudioInputSetArgs),
    /// Clear the physical audio input from an audio Track.
    Clear(IdArg),
}

#[derive(Debug, Args)]
pub struct AudioInputSetArgs {
    /// Id of the audio Track to route.
    #[arg(long)]
    pub track_id: TrackId,
    /// Zero-based physical input channel index on the audio device.
    #[arg(long)]
    pub channel_index: u32,
}

#[derive(Debug, Subcommand)]
pub enum MidiInputCommand {
    /// Set the MIDI input source and channel filter for an instrument Track.
    Set(MidiInputSetArgs),
    /// Clear the MIDI input route from an instrument Track.
    Clear(IdArg),
}

#[derive(Debug, Args)]
pub struct MidiInputSetArgs {
    /// Id of the instrument Track to route.
    #[arg(long)]
    pub track_id: TrackId,
    /// MIDI input device id; omit to accept input from any device.
    #[arg(long)]
    pub device_id: Option<String>,
    /// MIDI channel number in the inclusive range 1..=16; omit to accept all channels.
    #[arg(long)]
    pub channel: Option<u8>,
}

#[derive(Debug, Args)]
pub struct IdArg {
    /// Id of the target Track.
    #[arg(long)]
    pub track_id: TrackId,
}

#[derive(Debug, Subcommand)]
pub enum AudioClipCommand {
    /// List Audio Clips with their arrangement positions and mix state.
    List,
    /// Add an Asset to the arrangement as an Audio Clip.
    AddAsset(AudioClipAddAssetArgs),
    /// Update one Audio Clip; supply --patch for a JSON patch or the individual field flags.
    ///
    /// Gain is specified in dB and clamped to -90..=24; pan is clamped to -1.0..=1.0. --patch is
    /// mutually exclusive with the individual field flags.
    Update(AudioClipUpdateArgs),
    /// Change where an Audio Clip starts on the arrangement and which source sample range it plays.
    Trim(AudioClipTrimArgs),
    /// Split one Audio Clip into two Clips at an arrangement tick.
    Split(ClipSplitArgs),
    /// Duplicate one Audio Clip under a new identity.
    Duplicate(ClipIdArg),
    /// Merge contiguous Audio Clips with matching mix settings as one edit.
    Merge(ClipMergeArgs),
    /// Create an equal-power crossfade across the time overlap of two Audio Clips on the same Track.
    ///
    /// The two Clips must be different, live on the same Track, and overlap in time. The earlier
    /// Clip fades out and the later Clip fades in across the overlap; the two ids may be given in
    /// either order.
    Crossfade(AudioClipCrossfadeArgs),
}

#[derive(Debug, Args)]
pub struct AudioClipAddAssetArgs {
    /// Id of the imported Asset to place on the arrangement.
    #[arg(long)]
    pub asset_id: String,
    /// Display name for the new Audio Clip.
    #[arg(long)]
    pub name: String,
    /// Absolute arrangement start position in timeline ticks; omit to append the Clip after the last existing Audio Clip.
    #[arg(long)]
    pub start_tick: Option<u64>,
    /// Destination Track id; omit to use the first existing audio Track, creating one named `Audio 1` when no audio Track exists.
    #[arg(long)]
    pub track_id: Option<TrackId>,
}

#[derive(Debug, Args)]
pub struct AudioClipUpdateArgs {
    /// Id of the Audio Clip to update.
    #[arg(long)]
    pub clip_id: ClipId,
    /// JSON object patch with the allowed fields name, trackId, startTick, timelineDuration, sourceRange, gainDb, pan, fadeIn, fadeOut, fadeShape, loopEnabled, and muted; mutually exclusive with the individual field flags.
    #[arg(long, conflicts_with_all = ["name", "track_id", "start_tick", "gain_db", "pan", "loop_enabled", "muted"])]
    pub patch: Option<String>,
    /// New display name.
    #[arg(long)]
    pub name: Option<String>,
    /// Destination Track id.
    #[arg(long)]
    pub track_id: Option<TrackId>,
    /// Absolute arrangement start position in timeline ticks.
    #[arg(long)]
    pub start_tick: Option<u64>,
    /// Clip gain in dB; non-finite values are rejected and the value is clamped to -90..=24.
    #[arg(long, value_parser = finite_f64, allow_hyphen_values = true)]
    pub gain_db: Option<f64>,
    /// Clip stereo pan; non-finite values are rejected and values are clamped to -1.0 (left) through 1.0 (right).
    #[arg(long, value_parser = finite_f64, allow_hyphen_values = true)]
    pub pan: Option<f64>,
    /// Loop or unloop this Clip's source material.
    #[arg(long)]
    pub loop_enabled: Option<bool>,
    /// Mute or unmute only this Clip's output.
    #[arg(long)]
    pub muted: Option<bool>,
}

#[derive(Debug, Args)]
pub struct AudioClipTrimArgs {
    /// Id of the Audio Clip to trim.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Absolute arrangement start position in timeline ticks after the trim.
    #[arg(long)]
    pub start_tick: u64,
    /// Inclusive start of the source sample range in samples from the beginning of the Asset.
    #[arg(long)]
    pub source_start: u64,
    /// Exclusive end of the source sample range in samples; must be greater than --source-start.
    #[arg(long)]
    pub source_end: u64,
}

#[derive(Debug, Args)]
pub struct ClipSplitArgs {
    /// Id of the Clip to split.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Absolute arrangement position in timeline ticks at which to split.
    #[arg(long)]
    pub split_tick: u64,
}

#[derive(Debug, Args)]
pub struct ClipIdArg {
    /// Id of the target Clip.
    #[arg(long)]
    pub clip_id: ClipId,
}

#[derive(Debug, Args)]
pub struct ClipMergeArgs {
    /// Id of the earlier Clip.
    #[arg(long)]
    pub first_clip_id: ClipId,
    /// Id of the immediately following Clip.
    #[arg(long)]
    pub second_clip_id: ClipId,
}

#[derive(Debug, Args)]
pub struct AudioClipCrossfadeArgs {
    /// Id of one Clip in the crossfade pair.
    #[arg(long)]
    pub first_clip_id: ClipId,
    /// Id of the other Clip in the crossfade pair; the two ids may be given in either order.
    #[arg(long)]
    pub second_clip_id: ClipId,
}

#[derive(Debug, Subcommand)]
pub enum MidiClipCommand {
    /// Edit MIDI notes directly using MIDI values and Clip-relative ticks.
    Note {
        #[command(subcommand)]
        command: MidiNoteCommand,
    },
    /// Edit instrument events.
    InstrumentEvent {
        #[command(subcommand)]
        command: InstrumentEventCommand,
    },

    /// List MIDI Clips with their arrangement positions and note counts.
    List,
    /// Create an empty MIDI Clip on a Track at an absolute arrangement tick.
    Create(MidiClipCreateArgs),
    /// Import a MIDI Asset to the arrangement as a MIDI Clip.
    AddAsset(MidiClipAddAssetArgs),
    /// Update one MIDI Clip; supply --patch for a JSON patch or the individual field flags.
    ///
    /// --patch is mutually exclusive with the individual field flags.
    Update(MidiClipUpdateArgs),
    /// Change a MIDI Clip's arrangement start and duration in timeline ticks.
    Trim(MidiClipTrimArgs),
    /// Split one MIDI Clip into two Clips at an arrangement tick.
    Split(ClipSplitArgs),
    /// Merge adjacent MIDI Clips, including their notes and performance events.
    Merge(ClipMergeArgs),
    /// Duplicate one MIDI Clip under a new identity.
    Duplicate(ClipIdArg),
}

#[derive(Debug, Args)]
pub struct MidiClipCreateArgs {
    /// Destination instrument Track id.
    #[arg(long)]
    pub track_id: TrackId,
    /// Absolute arrangement start position in timeline ticks; the project timebase defines ticks per beat.
    #[arg(long)]
    pub start_tick: u64,
    /// Clip length in timeline ticks.
    #[arg(long)]
    pub duration_ticks: u64,
    /// Display name for the new MIDI Clip.
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Args)]
pub struct MidiClipAddAssetArgs {
    /// Id of the imported MIDI Asset to place on the arrangement.
    #[arg(long)]
    pub asset_id: String,
    /// Display name for the new MIDI Clip.
    #[arg(long)]
    pub name: String,
    /// Absolute arrangement start position in timeline ticks; omit to place the Clip at arrangement tick 0.
    #[arg(long)]
    pub start_tick: Option<u64>,
    /// Destination instrument Track id; omit to use the first existing instrument Track, creating one named `Instrument 1` when no instrument Track exists.
    #[arg(long)]
    pub track_id: Option<TrackId>,
}

#[derive(Debug, Args)]
pub struct MidiClipUpdateArgs {
    /// Id of the MIDI Clip to update.
    #[arg(long)]
    pub clip_id: ClipId,
    /// JSON object patch with the allowed fields name, trackId, startTick, durationTicks, notes, events, muted, and loopEnabled; mutually exclusive with the individual field flags.
    #[arg(long, conflicts_with_all = ["name", "track_id", "start_tick", "duration_ticks", "muted", "loop_enabled"])]
    pub patch: Option<String>,
    /// New display name.
    #[arg(long)]
    pub name: Option<String>,
    /// Destination instrument Track id.
    #[arg(long)]
    pub track_id: Option<TrackId>,
    /// Absolute arrangement start position in timeline ticks.
    #[arg(long)]
    pub start_tick: Option<u64>,
    /// Clip length in timeline ticks.
    #[arg(long)]
    pub duration_ticks: Option<u64>,
    /// Mute or unmute only this Clip's output.
    #[arg(long)]
    pub muted: Option<bool>,
    /// Loop or unloop this Clip's contents.
    #[arg(long)]
    pub loop_enabled: Option<bool>,
}

#[derive(Debug, Args)]
pub struct MidiClipTrimArgs {
    /// Id of the MIDI Clip to trim.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Absolute arrangement start position in timeline ticks after the trim.
    #[arg(long)]
    pub start_tick: u64,
    /// Clip length in timeline ticks after the trim.
    #[arg(long)]
    pub duration_ticks: u64,
}

#[derive(Debug, Subcommand)]
pub enum MidiNoteCommand {
    /// Insert many MIDI Notes into a Clip from a JSON array in one mutation.
    Insert(MidiNoteBulkArgs),
    /// Replace fields on many MIDI Notes in one mutation from a JSON array of updates.
    UpdateMany(MidiNoteUpdatesArgs),
    /// Remove many MIDI Notes from a Clip by id list or JSON array.
    RemoveMany(MidiNoteIdsArgs),
    /// Move selected MIDI Notes onto a tick grid.
    Quantize(MidiNoteQuantizeArgs),
    /// Transpose and re-velocity selected MIDI Notes in one mutation.
    Transform(MidiNoteTransformArgs),
    /// Duplicate selected MIDI Notes by a tick offset.
    Duplicate(MidiNoteDuplicateArgs),
}

#[derive(Debug, Args)]
pub struct MidiNoteBulkArgs {
    /// Id of the MIDI Clip that receives the Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Inline JSON array of notes; each element is an object with pitch, startTick, durationTicks, velocity, and channel. Mutually exclusive with --notes-file and --stdin.
    #[arg(long, alias = "notes")]
    pub notes_json: Option<String>,
    /// Path to a JSON file containing an array of notes; mutually exclusive with --notes-json and --stdin.
    #[arg(long)]
    pub notes_file: Option<PathBuf>,
    /// Read the notes JSON array from stdin; mutually exclusive with --notes-json and --notes-file.
    #[arg(long)]
    pub stdin: bool,
}

#[derive(Debug, Subcommand)]
pub enum MusicCommand {
    /// Manage timeline markers.
    Marker {
        #[command(subcommand)]
        command: MarkerCommand,
    },
    /// Manage tempo and time signature.
    Timebase {
        #[command(subcommand)]
        command: TimebaseCommand,
    },

    /// Export one MIDI Clip or Track as a Standard MIDI File.
    ExportMidi(MidiExportArgs),
    /// Create and resize MIDI Clips using absolute musical bar:beat positions rather than raw ticks.
    ///
    /// Use this for arrangement-absolute placement in musical coordinates. Use `clip midi` for
    /// Clip placement expressed directly in timeline ticks.
    MidiClip {
        #[command(subcommand)]
        command: MusicMidiClipCommand,
    },
    /// List, read, insert, update, remove, and transform Notes using note names and bar:beat positions.
    ///
    /// Use this for musical notation such as pitch C4, position 5:1, and duration 1/8. Use
    /// `clip midi note` for raw MIDI pitch numbers and Clip-relative ticks.
    Note {
        #[command(subcommand)]
        command: MusicNoteCommand,
    },
    /// List, add, update, and remove named timeline regions in musical positions.
    Region {
        #[command(subcommand)]
        command: MusicRegionCommand,
    },
    /// Resolve chord symbols and manage harmony events over absolute musical ranges.
    Harmony {
        #[command(subcommand)]
        command: MusicHarmonyCommand,
    },
    /// Insert and preview reusable rhythmic phrases anchored to musical positions.
    Phrase {
        #[command(subcommand)]
        command: MusicPhraseCommand,
    },
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("scope").required(true).args(["clip_id", "track_id"])))]
pub struct MidiExportArgs {
    /// MIDI Clip to export.
    #[arg(long)]
    pub clip_id: Option<ClipId>,
    /// Track whose MIDI Clips will be exported.
    #[arg(long)]
    pub track_id: Option<TrackId>,
    /// Destination MIDI file.
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Debug, Subcommand)]
pub enum MusicHarmonyCommand {
    /// Resolve a chord symbol to its tones without storing it.
    Resolve(MusicalHarmonyResolveArgs),
    /// List stored harmony events with their absolute musical ranges.
    List,
    /// Insert harmony events from a JSON array in one mutation.
    Insert(MusicalHarmonyInsertArgs),
    /// Update one harmony event's range or chord definition from a JSON patch object.
    Update(MusicalHarmonyUpdateArgs),
    /// Remove harmony events by id list in one mutation.
    Remove(MusicalHarmonyRemoveArgs),
    /// Realize stored harmony events into MIDI Notes on a Clip using an optional rhythm pattern.
    Realize(MusicalHarmonyRealizeArgs),
}

#[derive(Debug, Args)]
pub struct MusicalHarmonyResolveArgs {
    /// Chord symbol to resolve, such as `C`, `Dm9`, or `G7(b9,#11)/F`.
    #[arg(long)]
    pub chord: String,
}

#[derive(Debug, Args)]
pub struct MusicalHarmonyInsertArgs {
    /// Inline JSON array of harmony events; each element is an object with start, end, and one of chord or explicit pitches/root/bass/label. Mutually exclusive with --events-file.
    #[arg(long, alias = "events")]
    pub events_json: Option<String>,
    /// Path to a JSON file containing an array of harmony events; mutually exclusive with --events-json.
    #[arg(long)]
    pub events_file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct MusicalHarmonyUpdateArgs {
    /// Id of the harmony event to update.
    #[arg(long)]
    pub event_id: String,
    /// JSON object patch; top-level fields are start, end, chord, pitches, root, bass, label. eventId must not appear in the patch. Provide either a full chord symbol or explicit tone fields, not a partial merge of both.
    #[arg(long, alias = "patch")]
    pub patch_json: String,
}

#[derive(Debug, Args)]
pub struct MusicalHarmonyRemoveArgs {
    /// JSON array of harmony event ids to remove.
    #[arg(long, alias = "event-ids")]
    pub event_ids_json: String,
}

#[derive(Debug, Args)]
pub struct MusicalHarmonyRealizeArgs {
    /// Id of the destination MIDI Clip that receives the realized Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Optional half-open range start on the arrangement as a musical position in bar:beat or bar:beat+fraction notation; restricts which harmony events are realized.
    #[arg(long)]
    pub start: Option<String>,
    /// Optional half-open range end on the arrangement as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub end: Option<String>,
    /// Lowest octave used for deterministic chord voicing; defaults to 3.
    #[arg(long)]
    #[arg(allow_hyphen_values = true)]
    pub lowest_octave: Option<i8>,
    /// Inline JSON rhythm object; top-level fields are length (whole-note fraction) and steps (array of offset, duration, optional velocity). Mutually exclusive with --rhythm-file.
    #[arg(long)]
    pub rhythm_json: Option<String>,
    /// Path to a JSON file containing the rhythm object; mutually exclusive with --rhythm-json.
    #[arg(long)]
    pub rhythm_file: Option<PathBuf>,
    /// MIDI velocity 1..=127 applied to realized Notes; defaults to 100 when omitted.
    #[arg(long)]
    pub velocity: Option<u8>,
    /// MIDI channel number in the inclusive range 1..=16 applied to realized Notes; defaults to 1 when omitted.
    #[arg(long)]
    pub channel: Option<u8>,
}

#[derive(Debug, Subcommand)]
pub enum MusicPhraseCommand {
    /// Insert a phrase's pattern and placements as MIDI Notes on a Clip in one mutation.
    Insert(MusicalPhraseInsertArgs),
    /// Resolve a phrase and return the Notes it would create without storing them.
    Preview(MusicalPhrasePreviewArgs),
}

#[derive(Debug, Args)]
pub struct MusicalPhraseInsertArgs {
    /// Id of the destination MIDI Clip.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Inline JSON object with pattern (length, notes with offset, duration, semitones, optional velocity) and placements (array of position, anchor, repeats 1..=256). clipId must not appear inside. Mutually exclusive with --phrase-file.
    #[arg(long, alias = "phrase")]
    pub phrase_json: Option<String>,
    /// Path to a JSON file containing the phrase object; mutually exclusive with --phrase-json.
    #[arg(long)]
    pub phrase_file: Option<PathBuf>,
    /// MIDI channel number in the inclusive range 1..=16 applied to inserted Notes; defaults to 1 when omitted.
    #[arg(long)]
    pub channel: Option<u8>,
}

#[derive(Debug, Args)]
pub struct MusicalPhrasePreviewArgs {
    /// Id of the MIDI Clip the phrase would target.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Inline JSON object with pattern (length, notes with offset, duration, semitones, optional velocity) and placements (array of position, anchor, repeats 1..=256). clipId must not appear inside. Mutually exclusive with --phrase-file.
    #[arg(long, alias = "phrase")]
    pub phrase_json: Option<String>,
    /// Path to a JSON file containing the phrase object; mutually exclusive with --phrase-json.
    #[arg(long)]
    pub phrase_file: Option<PathBuf>,
    /// MIDI channel number in the inclusive range 1..=16 used when resolving Notes; defaults to 1 when omitted.
    #[arg(long)]
    pub channel: Option<u8>,
    /// Include the fully resolved Notes in the preview response, using musical pitch, position, and duration notation.
    #[arg(long)]
    pub include_notes: bool,
}

#[derive(Debug, Subcommand)]
pub enum MusicMidiClipCommand {
    /// Create a MIDI Clip spanning an absolute musical range on a Track.
    Create(MusicalMidiClipCreateArgs),
    /// Change a MIDI Clip's absolute musical start or end, keeping Note positions in arrangement coordinates.
    ///
    /// At least one of --start or --end is required. Notes that would fall outside the resized Clip
    /// cause the whole mutation to fail rather than being cropped or deleted.
    Resize(MusicalMidiClipResizeArgs),
}

#[derive(Debug, Args)]
pub struct MusicalMidiClipCreateArgs {
    /// Destination instrument Track id.
    #[arg(long)]
    pub track_id: TrackId,
    /// Absolute arrangement start as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub start: String,
    /// Absolute arrangement end as a musical position in bar:beat or bar:beat+fraction notation; must be after --start.
    #[arg(long)]
    pub end: String,
    /// Display name for the new MIDI Clip.
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Args)]
pub struct MusicalMidiClipResizeArgs {
    /// Id of the MIDI Clip to resize.
    #[arg(long)]
    pub clip_id: ClipId,
    /// New absolute arrangement start as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub start: Option<String>,
    /// New absolute arrangement end as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub end: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum MusicNoteCommand {
    /// List Notes in a half-open musical range, returning any Note whose interval overlaps the range.
    ///
    /// Exactly one of --clip-id or --track-id is required; supplying both or neither fails. A
    /// range is optional with --clip-id, but --start and --end must be provided together, and
    /// both are required with --track-id. The range is the half-open interval
    /// [start, end): a Note is returned when its own interval overlaps the range, even if its
    /// start lies outside it. Results are grouped per Clip for Track scope. Note ids appear only
    /// with --include-ids; raw MIDI and tick values appear only with --raw.
    List(MusicalNoteListArgs),
    /// Read one Note by Clip id and Note id.
    Get(MusicalNoteGetArgs),
    /// Insert Notes into a Clip from a JSON array in one mutation, using musical pitch, position, and duration.
    Insert(MusicalNoteBulkArgs),
    /// Update fields on one Note using musical pitch, position, and duration.
    Update(MusicalNoteUpdateArgs),
    /// Remove one Note from a Clip by Note id.
    Remove(MusicalNoteRemoveArgs),
    /// Transform Notes whose start lies in a half-open musical range in one atomic mutation.
    ///
    /// Exactly one of --clip-id or --track-id is required; supplying both or neither fails. A
    /// range is optional with --clip-id, but --start and --end must be provided together, and
    /// both are required with --track-id. Selection uses each Note's start
    /// position inside [start, end): a Note that merely overlaps the range without starting in it
    /// is not selected. --pitch and --channel filter on pre-transform values. --timing-offset is a
    /// signed whole-note fraction such as +1/48 or -1/48. --velocity-offset results clamp to
    /// MIDI velocity 1..127. A --transpose-semitones result outside MIDI pitch 0..127 fails the
    /// whole mutation, as does a timing shift that moves a Note outside its Clip. The mutation
    /// fails when no Note is selected or when no Note actually changes.
    Transform(MusicalNoteTransformArgs),
}

#[derive(Debug, Args)]
pub struct MusicalNoteBulkArgs {
    /// Id of the MIDI Clip that receives the Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Shorten notes that extend past the clip end; notes must still start inside the clip.
    #[arg(long)]
    pub clip_to_end: bool,
    /// Inline JSON array of notes; each element is an object with pitch (note name such as C4), position (arrangement-absolute bar:beat), duration (whole-note fraction such as 1/8), and optional lyric, velocity (1..=127, default 100) and channel (1..=16, default 1). Mutually exclusive with --notes-file and --stdin.
    #[arg(long, alias = "notes")]
    pub notes_json: Option<String>,
    /// Path to a JSON file containing an array of musical notes; mutually exclusive with --notes-json and --stdin.
    #[arg(long)]
    pub notes_file: Option<PathBuf>,
    /// Read the notes JSON array from stdin; mutually exclusive with --notes-json and --notes-file.
    #[arg(long)]
    pub stdin: bool,
}

#[derive(Debug, Args)]
pub struct MusicalNoteListArgs {
    /// Scope to one MIDI Clip; mutually exclusive with --track-id and exactly one scope option is required.
    #[arg(long)]
    pub clip_id: Option<ClipId>,
    /// Scope to every MIDI Clip on one Track; mutually exclusive with --clip-id, and --start and --end are required with this scope.
    #[arg(long)]
    pub track_id: Option<TrackId>,
    /// Half-open range start as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be provided together with --end, and both are required with --track-id.
    #[arg(long)]
    pub start: Option<String>,
    /// Half-open range end as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be provided together with --start, and both are required with --track-id.
    #[arg(long)]
    pub end: Option<String>,
    /// Include stable Note ids in the response.
    #[arg(long)]
    pub include_ids: bool,
    /// Return raw MIDI and tick values instead of musical coordinates; Note absoluteTick is arrangement-absolute while Note startTick is Clip-relative, and the response includes Clip startTick and timebase metadata.
    #[arg(long)]
    pub raw: bool,
}

#[derive(Debug, Args)]
pub struct MusicalNoteGetArgs {
    /// Id of the MIDI Clip containing the Note.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Id of the Note to read.
    #[arg(long)]
    pub note_id: String,
}

#[derive(Debug, Args)]
pub struct MusicalNoteUpdateArgs {
    /// Set the lyric assigned to the Note.
    #[arg(long, conflicts_with = "clear_lyric")]
    pub lyric: Option<String>,
    /// Remove the Note lyric.
    #[arg(long)]
    pub clear_lyric: bool,
    /// Id of the MIDI Clip containing the Note.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Id of the Note to update.
    #[arg(long)]
    pub note_id: String,
    /// New pitch as a note name such as C4 or F#3.
    #[arg(long)]
    pub pitch: Option<String>,
    /// New arrangement-absolute position as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub position: Option<String>,
    /// New duration as a whole-note fraction such as 1/8 or 3/16.
    #[arg(long)]
    pub duration: Option<String>,
    /// New MIDI velocity 1..=127.
    #[arg(long)]
    pub velocity: Option<u8>,
    /// New MIDI channel number in the inclusive range 1..=16.
    #[arg(long)]
    pub channel: Option<u8>,
}

#[derive(Debug, Args)]
pub struct MusicalNoteRemoveArgs {
    /// Id of the MIDI Clip containing the Note.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Id of the Note to remove.
    #[arg(long)]
    pub note_id: String,
}

#[derive(Debug, Args)]
pub struct MusicalNoteTransformArgs {
    /// Scope to one MIDI Clip; mutually exclusive with --track-id and exactly one scope option is required.
    #[arg(long)]
    pub clip_id: Option<ClipId>,
    /// Scope to every MIDI Clip on one Track; mutually exclusive with --clip-id, and --start and --end are required with this scope.
    #[arg(long)]
    pub track_id: Option<TrackId>,
    /// Half-open selection range start as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; selects Notes whose start lies in the range; must be provided together with --end, and both are required with --track-id.
    #[arg(long)]
    pub start: Option<String>,
    /// Half-open selection range end as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be provided together with --start, and both are required with --track-id.
    #[arg(long)]
    pub end: Option<String>,
    /// Pre-transform pitch filter as a note name such as D2; only Notes currently at this pitch are selected.
    #[arg(long)]
    pub pitch: Option<String>,
    /// Pre-transform MIDI channel filter in the inclusive range 1..=16; only Notes currently on this channel are selected.
    #[arg(long)]
    pub channel: Option<u8>,
    /// Signed whole-note timing displacement such as +1/48 or -1/48 applied to every selected Note; a resulting Note outside its Clip fails the whole mutation.
    #[arg(long, allow_hyphen_values = true)]
    pub timing_offset: Option<String>,
    /// Signed velocity displacement added to every selected Note and clamped to MIDI velocity 1..127.
    #[arg(long, allow_hyphen_values = true)]
    pub velocity_offset: Option<i32>,
    /// Signed semitone transposition applied to every selected Note; a resulting pitch outside MIDI 0..127 fails the whole mutation.
    #[arg(long, allow_hyphen_values = true)]
    pub transpose_semitones: Option<i16>,
}

#[derive(Debug, Subcommand)]
pub enum MusicRegionCommand {
    /// List named timeline regions with their absolute musical ranges.
    List,
    /// Add a named region spanning an absolute musical range.
    Add(MusicalRegionAddArgs),
    /// Update a region's name or absolute musical range.
    Update(MusicalRegionUpdateArgs),
    /// Remove one region by id.
    Remove(MusicalRegionIdArgs),
}

#[derive(Debug, Args)]
pub struct MusicalRegionAddArgs {
    /// Free-form region name such as Intro or Verse; names are not constrained to a fixed set and may repeat.
    #[arg(long)]
    pub name: String,
    /// Absolute arrangement start as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub start: String,
    /// Absolute arrangement end as a musical position in bar:beat or bar:beat+fraction notation; must be after --start.
    #[arg(long)]
    pub end: String,
}

#[derive(Debug, Args)]
pub struct MusicalRegionUpdateArgs {
    /// Id of the region to update.
    #[arg(long)]
    pub region_id: String,
    /// New free-form region name.
    #[arg(long)]
    pub name: Option<String>,
    /// New absolute arrangement start as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub start: Option<String>,
    /// New absolute arrangement end as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub end: Option<String>,
}

#[derive(Debug, Args)]
pub struct MusicalRegionIdArgs {
    /// Id of the region.
    #[arg(long)]
    pub region_id: String,
}

#[derive(Debug, Args)]
pub struct MidiNoteUpdatesArgs {
    /// Id of the MIDI Clip containing the Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// JSON array of updates; each element is an object with noteId and a patch object of note, startTick, durationTicks, velocity, and channel.
    #[arg(long)]
    pub updates_json: String,
}

#[derive(Debug, Args)]
pub struct MidiNoteIdsArgs {
    /// Id of the MIDI Clip containing the Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Comma-separated Note ids; mutually exclusive with --note-ids-json.
    #[arg(long, visible_alias = "note-id", value_delimiter = ',')]
    pub note_ids: Vec<String>,
    /// JSON array of Note ids as an alternative to --note-ids; the two cannot be combined.
    #[arg(long)]
    pub note_ids_json: Option<String>,
}

#[derive(Debug, Args)]
pub struct MidiNoteQuantizeArgs {
    /// Id of the MIDI Clip containing the Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Comma-separated Note ids; mutually exclusive with --note-ids-json.
    #[arg(long, visible_alias = "note-id", value_delimiter = ',')]
    pub note_ids: Vec<String>,
    /// JSON array of Note ids as an alternative to --note-ids; the two cannot be combined.
    #[arg(long)]
    pub note_ids_json: Option<String>,
    /// Quantization grid length in timeline ticks; the project timebase defines ticks per beat.
    #[arg(long)]
    pub grid_ticks: u64,
}

#[derive(Debug, Args)]
pub struct MidiNoteTransformArgs {
    /// Id of the MIDI Clip containing the Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Comma-separated Note ids; mutually exclusive with --note-ids-json.
    #[arg(long, visible_alias = "note-id", value_delimiter = ',')]
    pub note_ids: Vec<String>,
    /// JSON array of Note ids as an alternative to --note-ids; the two cannot be combined.
    #[arg(long)]
    pub note_ids_json: Option<String>,
    /// Signed semitone transposition applied to every selected Note; the resulting pitch clamps to MIDI 0..127.
    #[arg(long, default_value_t = 0)]
    #[arg(allow_hyphen_values = true)]
    pub transpose_semitones: i16,
    /// Signed velocity displacement applied to every selected Note; the resulting velocity clamps to MIDI 1..127.
    #[arg(long, default_value_t = 0)]
    #[arg(allow_hyphen_values = true)]
    pub velocity_offset: i16,
}

#[derive(Debug, Args)]
pub struct MidiNoteDuplicateArgs {
    /// Id of the MIDI Clip containing the Notes.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Comma-separated Note ids; mutually exclusive with --note-ids-json.
    #[arg(long, visible_alias = "note-id", value_delimiter = ',')]
    pub note_ids: Vec<String>,
    /// JSON array of Note ids as an alternative to --note-ids; the two cannot be combined.
    #[arg(long)]
    pub note_ids_json: Option<String>,
    /// Tick offset applied to each duplicated Note relative to its original Clip-relative start.
    #[arg(long)]
    pub offset_ticks: u64,
}

#[derive(Debug, Subcommand)]
pub enum ClipCommand {
    /// Edit audio clips.
    Audio {
        #[command(subcommand)]
        command: AudioClipCommand,
    },
    /// Edit MIDI clips and their contents.
    Midi {
        #[command(subcommand)]
        command: MidiClipCommand,
    },

    /// Remove Audio and MIDI Clips by id list or JSON array in one mutation.
    Remove(ClipRemoveArgs),
    /// Paste copied Audio and MIDI Clips at an absolute arrangement tick in one mutation.
    Paste(ClipPasteArgs),
}

#[derive(Debug, Args)]
pub struct ClipRemoveArgs {
    /// Comma-separated Audio Clip ids; mutually exclusive with --audio-clip-ids-json.
    #[arg(long, visible_alias = "audio-clip-id", value_delimiter = ',')]
    pub audio_clip_ids: Vec<ClipId>,
    /// Comma-separated MIDI Clip ids; mutually exclusive with --midi-clip-ids-json.
    #[arg(long, visible_alias = "midi-clip-id", value_delimiter = ',')]
    pub midi_clip_ids: Vec<ClipId>,
    /// JSON array of Audio Clip ids as an alternative to --audio-clip-ids; the two cannot be combined.
    #[arg(long)]
    pub audio_clip_ids_json: Option<String>,
    /// JSON array of MIDI Clip ids as an alternative to --midi-clip-ids; the two cannot be combined.
    #[arg(long)]
    pub midi_clip_ids_json: Option<String>,
}

#[derive(Debug, Args)]
pub struct ClipPasteArgs {
    /// Comma-separated Audio Clip ids to paste; mutually exclusive with --audio-clip-ids-json.
    #[arg(long, visible_alias = "audio-clip-id", value_delimiter = ',')]
    pub audio_clip_ids: Vec<ClipId>,
    /// Comma-separated MIDI Clip ids to paste; mutually exclusive with --midi-clip-ids-json.
    #[arg(long, visible_alias = "midi-clip-id", value_delimiter = ',')]
    pub midi_clip_ids: Vec<ClipId>,
    /// JSON array of Audio Clip ids as an alternative to --audio-clip-ids; the two cannot be combined.
    #[arg(long)]
    pub audio_clip_ids_json: Option<String>,
    /// JSON array of MIDI Clip ids as an alternative to --midi-clip-ids; the two cannot be combined.
    #[arg(long)]
    pub midi_clip_ids_json: Option<String>,
    /// Absolute arrangement destination in timeline ticks for the pasted Clips.
    #[arg(long)]
    pub start_tick: u64,
}

#[derive(Debug, Subcommand)]
pub enum MarkerCommand {
    /// Add a named marker at an absolute musical position.
    Add(MarkerAddArgs),
    /// Update a marker's name or absolute musical position.
    Update(MarkerUpdateArgs),
    /// Remove one marker by id.
    Remove(MarkerIdArgs),
}

#[derive(Debug, Args)]
pub struct MarkerAddArgs {
    /// Marker display name.
    #[arg(long)]
    pub name: String,
    /// Absolute arrangement position as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub position: String,
}

#[derive(Debug, Args)]
pub struct MarkerUpdateArgs {
    /// Id of the marker to update.
    #[arg(long)]
    pub marker_id: String,
    /// New marker display name.
    #[arg(long)]
    pub name: Option<String>,
    /// New absolute arrangement position as a musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub position: Option<String>,
}

#[derive(Debug, Args)]
pub struct MarkerIdArgs {
    /// Id of the marker.
    #[arg(long)]
    pub marker_id: String,
}

#[derive(Debug, Subcommand)]
pub enum TimebaseCommand {
    /// Read all tempo and meter changes.
    GetMap,
    /// Replace tempo and meter changes with a JSON object.
    SetMap {
        /// Tempo and time-signature change arrays, inline JSON or @file.
        #[arg(long)]
        map_json: String,
    },
    /// Update the project tempo and time signature; only the supplied fields change.
    Update(TimebaseArgs),
}

#[derive(Debug, Args)]
pub struct TimebaseArgs {
    /// Tempo at tick zero in beats per minute; must be finite and positive.
    #[arg(long, value_parser = finite_f64)]
    pub bpm: Option<f64>,
    /// Time signature numerator, such as 4 in 4/4; must be within 1..=255.
    #[arg(long)]
    pub time_signature_numerator: Option<u8>,
    /// Time signature denominator, such as 4 in 4/4; must be one of 1, 2, 4, 8, 16, or 32.
    #[arg(long)]
    pub time_signature_denominator: Option<u8>,
}

#[derive(Debug, Subcommand)]
pub enum RangeCommand {
    /// Set the range boundaries and whether the range is enabled.
    Set(RangeArgs),
}

#[derive(Debug, Args)]
pub struct RangeArgs {
    /// Enable or disable the range; defaults to false when omitted.
    #[arg(long)]
    pub enabled: Option<bool>,
    /// Range start as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long)]
    pub start: String,
    /// Range end as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be after --start.
    #[arg(long)]
    pub end: String,
}

#[derive(Debug, Subcommand)]
pub enum AutomationCommand {
    /// Read the lane for one canonical target.
    Get(AutomationTargetArgs),
    /// Evaluate scheduled values at bar-aligned musical grid positions.
    Evaluate(AutomationEvaluateArgs),
    /// Discover lanes across the project or a channel owner.
    List(AutomationListArgs),
    /// Replace a lane with absolute-tick points; values before/after points hold the endpoint.
    Set(AutomationSetArgs),
    /// Delete a target's lane and use its static value.
    Clear(AutomationTargetArgs),
}

#[derive(Debug, Args)]
pub struct AutomationEvaluateArgs {
    #[command(flatten)]
    pub target: AutomationTargetArgs,
    /// Start position as bar:beat, with an optional beat-relative fraction.
    #[arg(long)]
    pub start: String,
    /// Exclusive end position as bar:beat, with an optional beat-relative fraction.
    #[arg(long)]
    pub end: String,
    /// Grid as a fraction of a whole note, for example 1/16.
    #[arg(long)]
    pub grid: String,
    /// Sample rate used by the execution graph.
    #[arg(long)]
    pub sample_rate: u32,
}

#[derive(Debug, Args)]
pub struct AutomationTargetArgs {
    /// Track fader owner.
    #[arg(long, conflicts_with_all = ["bus_id", "master", "send_id", "sidechain_send_id", "device_id"])]
    pub track_id: Option<TrackId>,
    /// Group or Return fader owner.
    #[arg(long, conflicts_with_all = ["master", "send_id", "sidechain_send_id", "device_id"])]
    pub bus_id: Option<String>,
    /// Master gain.
    #[arg(long, conflicts_with_all = ["send_id", "sidechain_send_id", "device_id"])]
    pub master: bool,
    /// Parallel route level.
    #[arg(long, conflicts_with_all = ["device_id", "sidechain_send_id"])]
    pub send_id: Option<SendId>,
    /// Sidechain route level.
    #[arg(long, conflicts_with_all = ["device_id", "send_id"])]
    pub sidechain_send_id: Option<SidechainSendId>,
    /// VST3 instrument or effect ID.
    #[arg(long, requires = "parameter_id", conflicts_with = "parameter")]
    pub device_id: Option<DeviceId>,
    /// Stable VST3 parameter ID from device parameter list.
    #[arg(long, requires = "device_id", conflicts_with = "parameter")]
    pub parameter_id: Option<String>,
    /// Mixer parameter: volume/pan for Track, gain/pan for Bus, gain for Master, level for Send or Sidechain Send.
    #[arg(long, value_parser = ["volume", "pan", "gain", "level"])]
    pub parameter: Option<String>,
}

impl AutomationTargetArgs {
    fn into_target(self) -> Result<riffra_core::AutomationTarget, String> {
        use riffra_core::{AutomationTarget, BusMixParameter, TrackMixParameter};
        match (
            self.track_id,
            self.bus_id,
            self.master,
            self.send_id,
            self.sidechain_send_id,
            self.device_id,
            self.parameter_id,
            self.parameter.as_deref(),
        ) {
            (Some(track_id), None, false, None, None, None, None, Some("volume")) => {
                Ok(AutomationTarget::TrackMix {
                    track_id,
                    parameter: TrackMixParameter::Volume,
                })
            }
            (Some(track_id), None, false, None, None, None, None, Some("pan")) => {
                Ok(AutomationTarget::TrackMix {
                    track_id,
                    parameter: TrackMixParameter::Pan,
                })
            }
            (None, Some(bus_id), false, None, None, None, None, Some("gain")) => {
                Ok(AutomationTarget::BusMix {
                    bus_id,
                    parameter: BusMixParameter::Gain,
                })
            }
            (None, Some(bus_id), false, None, None, None, None, Some("pan")) => {
                Ok(AutomationTarget::BusMix {
                    bus_id,
                    parameter: BusMixParameter::Pan,
                })
            }
            (None, None, true, None, None, None, None, Some("gain")) => {
                Ok(AutomationTarget::MasterGain)
            }
            (None, None, false, Some(send_id), None, None, None, Some("level")) => {
                Ok(AutomationTarget::SendLevel { send_id })
            }
            (None, None, false, None, Some(sidechain_send_id), None, None, Some("level")) => {
                Ok(AutomationTarget::SidechainSendLevel { sidechain_send_id })
            }
            (None, None, false, None, None, Some(device_id), Some(parameter_id), None) => {
                Ok(AutomationTarget::DeviceParameter {
                    device_id,
                    parameter_id,
                })
            }
            _ => Err("select one automation target and its supported parameter".into()),
        }
    }
}

#[derive(Debug, Args)]
pub struct AutomationListArgs {
    /// Filter lanes owned by this Track, including its devices, sends, and sidechain sends.
    #[arg(long, conflicts_with_all = ["bus_id", "master"])]
    pub track_id: Option<TrackId>,
    /// Filter lanes owned by this Group or Return.
    #[arg(long, conflicts_with = "master")]
    pub bus_id: Option<String>,
    /// Filter Master gain and Master effect lanes.
    #[arg(long)]
    pub master: bool,
}

#[derive(Debug, Args)]
pub struct AutomationSetArgs {
    #[command(flatten)]
    pub target: AutomationTargetArgs,
    /// Interpolation between adjacent points.
    #[arg(long, default_value = "linear", value_parser = ["linear", "step"])]
    pub interpolation: String,
    /// JSON points with id, absolute tick, and value in the target's units.
    #[arg(
        long,
        conflicts_with = "points_file",
        required_unless_present = "points_file"
    )]
    pub points_json: Option<String>,
    /// File containing the JSON point array.
    #[arg(
        long,
        conflicts_with = "points_json",
        required_unless_present = "points_json"
    )]
    pub points_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum AssetCommand {
    /// Search the Asset library by free text; requires a running Riffra Host accessed with --attach.
    Search(LibrarySearchArgs),
    /// Update the tag or note on a library Asset; requires a running Riffra Host accessed with --attach.
    Update(LibraryAssetUpdateArgs),
    /// List library Assets related to one Asset; requires a running Riffra Host accessed with --attach.
    Related(LibraryIdArgs),

    /// Import a MIDI file from disk into the Asset library.
    ImportMidi(AssetImportMidiArgs),
    /// Start live playback of an imported Asset through the audio engine; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode.
    Preview(AssetPreviewArgs),
    /// Stop the currently playing Asset preview; requires a running Riffra Host accessed with --attach.
    StopPreview,
}

#[derive(Debug, Args)]
pub struct AssetImportMidiArgs {
    /// Path to the MIDI file to import.
    pub path: PathBuf,
    /// Library display name for the imported Asset; defaults to the file name.
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Args)]
pub struct AssetPreviewArgs {
    /// Id of the imported Asset to play.
    #[arg(long)]
    pub asset_id: String,
    /// Preview start offset in milliseconds from the beginning of the Asset; defaults to 0.
    #[arg(long, default_value_t = 0)]
    pub start_ms: u64,
    /// Optional exclusive preview end offset in milliseconds; omit to play to the end of the Asset.
    #[arg(long)]
    pub end_ms: Option<u64>,
    /// Loop the preview range; defaults to false when omitted.
    #[arg(long)]
    pub looped: Option<bool>,
    /// Linear playback gain applied to the preview; 1.0 is unity gain.
    #[arg(long, default_value_t = 1.0)]
    pub gain: f32,
}

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// List available projects with their ids and names.
    List,
    /// Create a new project and return its id.
    Create(ProjectCreateArgs),
    /// Open an existing project by id and make it active.
    Open(ProjectOpenArgs),
    /// Permanently delete a project that is not the active project.
    Delete(ProjectDeleteArgs),
    /// Rename the active project.
    Rename(ProjectRenameArgs),
    /// Export the active project to an output path.
    Export(ProjectExportArgs),
    /// Write the active project as a Score YAML song folder.
    ExportScore(ProjectExportScoreArgs),
    /// Write the active project's visual snapshot, its production data (controls, effects, routing, automation, ducking), and the renderer that draws it into a new folder.
    ExportVisual(ProjectExportVisualArgs),
    /// Write the notes and controls one built-in instrument track plays as an event sequence for `sonalloy render events`.
    ExportEvents(ProjectExportEventsArgs),
    /// Import a project file from disk and make it active.
    Import(ProjectImportArgs),
    /// Create and activate an editable project from Score YAML.
    ImportScore(ProjectImportScoreArgs),
    /// Update the active Project from its linked Score YAML file.
    ///
    /// Waits for an automatic update already in progress. `changed` is false when the Project
    /// already matches the file.
    RebuildScore(ProjectRebuildScoreArgs),
    /// Write the active Project's Score body back to its linked Score YAML file.
    RestoreScore,
    /// Write a file the linked Score refers to into the Project's song folder.
    Score {
        #[command(subcommand)]
        command: ProjectScoreCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProjectScoreCommand {
    /// Write a VST3's state into the song folder for score.yaml to refer to.
    WritePluginState(ProjectScoreWritePluginStateArgs),
    /// Write an audio clip's material into the song folder for score.yaml to refer to.
    WriteAudio(ProjectScoreWriteAudioArgs),
}

#[derive(Debug, Args)]
pub struct ProjectScoreWritePluginStateArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// ID of the device whose state is written.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Path relative to the song folder, such as `states/bass.json`.
    #[arg(long)]
    pub path: String,
}

#[derive(Debug, Args)]
pub struct ProjectScoreWriteAudioArgs {
    /// ID of the audio clip whose material is written.
    #[arg(long)]
    pub clip_id: ClipId,
    /// Path relative to the song folder, such as `audio/take-03.wav`.
    #[arg(long)]
    pub path: String,
}

#[derive(Debug, Subcommand)]
pub enum ScoreCommand {
    /// Diagnose Score syntax, source references, and playable content without creating a project.
    Validate(ScoreDocumentArgs),
    /// Expand a Score into its sections, instruments, lanes, notes, and events.
    Inspect(ScoreInspectArgs),
    /// Print the Score YAML language specification as Markdown.
    Spec(ScoreSpecArgs),
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum CliScoreSpecTopic {
    Overview,
    Structure,
    Pitch,
    Pattern,
    Chords,
    Materials,
    Sections,
    Instruments,
    Effects,
    Events,
    Mix,
    Diagnostics,
}

impl From<CliScoreSpecTopic> for riffra_api::params::ScoreSpecTopic {
    fn from(topic: CliScoreSpecTopic) -> Self {
        match topic {
            CliScoreSpecTopic::Overview => Self::Overview,
            CliScoreSpecTopic::Structure => Self::Structure,
            CliScoreSpecTopic::Pitch => Self::Pitch,
            CliScoreSpecTopic::Pattern => Self::Pattern,
            CliScoreSpecTopic::Chords => Self::Chords,
            CliScoreSpecTopic::Materials => Self::Materials,
            CliScoreSpecTopic::Sections => Self::Sections,
            CliScoreSpecTopic::Instruments => Self::Instruments,
            CliScoreSpecTopic::Effects => Self::Effects,
            CliScoreSpecTopic::Events => Self::Events,
            CliScoreSpecTopic::Mix => Self::Mix,
            CliScoreSpecTopic::Diagnostics => Self::Diagnostics,
        }
    }
}

#[derive(Debug, Args)]
pub struct ScoreSpecArgs {
    /// Topics to read, comma-separated; omit for a minimal template and the topic list.
    #[arg(long, value_enum, value_delimiter = ',')]
    pub topic: Vec<CliScoreSpecTopic>,
}

#[derive(Debug, Args)]
pub struct ScoreInspectArgs {
    /// Score YAML file to read.
    pub path: PathBuf,
    /// External instrument binding, repeated as ID=DEFINITION.
    #[arg(long = "bind", value_parser = parse_score_binding)]
    pub bindings: Vec<(String, PathBuf)>,
    /// Include every expanded event with its source location.
    #[arg(long)]
    pub events: bool,
}

#[derive(Debug, Args)]
pub struct ScoreDocumentArgs {
    /// Score YAML file to read.
    pub path: PathBuf,
    /// External instrument binding, repeated as ID=DEFINITION.
    #[arg(long = "bind", value_parser = parse_score_binding)]
    pub bindings: Vec<(String, PathBuf)>,
}

#[derive(Debug, Args)]
pub struct ProjectRebuildScoreArgs {
    /// Score YAML file; omit to read the Project's linked file.
    #[arg(long)]
    pub path: Option<PathBuf>,
    /// External instrument binding, repeated as ID=DEFINITION.
    #[arg(long = "bind", value_parser = parse_score_binding)]
    pub bindings: Vec<(String, PathBuf)>,
}

#[derive(Debug, Args)]
pub struct ProjectCreateArgs {
    /// Display name for the new project; omit to use a generated default.
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Args)]
pub struct ProjectOpenArgs {
    /// Id of the project to open, as reported by `project list`.
    pub project_id: String,
}

#[derive(Debug, Args)]
pub struct ProjectDeleteArgs {
    /// Id of the project to delete, as reported by `project list`.
    pub project_id: String,
}

#[derive(Debug, Args)]
pub struct ProjectRenameArgs {
    /// New display name for the active project.
    pub name: String,
}

#[derive(Debug, Args)]
pub struct ProjectImportArgs {
    /// Path to the project file to import.
    pub path: PathBuf,
}

#[derive(Debug, Args)]
pub struct ProjectImportScoreArgs {
    /// Score YAML file to import as a new project.
    pub path: PathBuf,
    /// External instrument binding, repeated as ID=DEFINITION.
    #[arg(long = "bind", value_parser = parse_score_binding)]
    pub bindings: Vec<(String, PathBuf)>,
}

fn parse_score_binding(value: &str) -> Result<(String, PathBuf), String> {
    let (id, path) = value.split_once('=').ok_or("expected ID=DEFINITION")?;
    if id.is_empty() || path.is_empty() {
        return Err("expected non-empty ID=DEFINITION".into());
    }
    Ok((id.into(), path.into()))
}

#[derive(Debug, Args)]
pub struct ProjectExportArgs {
    /// Output path for the exported project file.
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Debug, Args)]
pub struct ProjectExportVisualArgs {
    /// Folder to create; it must not exist.
    pub path: PathBuf,
    /// Also render the full arrangement to `master.wav` inside the folder and wait for completion (requires --attach).
    #[arg(long)]
    pub with_audio: bool,
}

#[derive(Debug, Args)]
pub struct ProjectExportEventsArgs {
    /// JSON file to create; it must not exist.
    pub path: PathBuf,
    /// Track whose built-in instrument plays the events; its mute is ignored.
    #[arg(long)]
    pub track_id: TrackId,
    /// Exported range: `entire-arrangement` (default) or `loop-range`; supplying --start and --end selects a time range, which cannot be combined with `loop-range`.
    #[arg(long, default_value = "entire-arrangement", value_parser = ["entire-arrangement", "loop-range"])]
    pub range: String,
    /// Range start as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be provided together with --end.
    #[arg(long)]
    pub start: Option<String>,
    /// Range end as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be provided together with --start.
    #[arg(long)]
    pub end: Option<String>,
    /// Score section name to export; requires --occurrence and cannot be combined with --start, --end, or --range loop-range.
    #[arg(long)]
    pub section: Option<String>,
    /// One-based occurrence of --section among Score regions with the same name.
    #[arg(long)]
    pub occurrence: Option<u32>,
    /// Frame rate the event positions use; pass the same rate to `sonalloy render events`. Defaults to 48000.
    #[arg(long)]
    pub sample_rate: Option<u32>,
}

#[derive(Debug, Args)]
pub struct ProjectExportScoreArgs {
    /// Song folder to create; it must not exist.
    pub path: PathBuf,
    /// Link the project to the exported Score so the YAML becomes its source of truth.
    #[arg(long)]
    pub link: bool,
}

#[derive(Debug, Subcommand)]
pub enum InstrumentCommand {
    /// Manage instrument definitions using Sonalloy.
    Definition {
        #[command(subcommand)]
        command: InstrumentDefinitionCommand,
    },
    /// Set a VST3 instrument on a track.
    Vst3 {
        #[command(subcommand)]
        command: InstrumentVst3Command,
    },
    /// List built-in and User Instruments available to apply to Tracks.
    List,
    /// Save a Sonalloy definition package as a User Instrument.
    Save(InstrumentSaveArgs),
    /// Export a User Instrument package to an output path.
    Export(InstrumentExportArgs),
    /// Create an Instrument Track and assign its instrument as one undoable edit.
    CreateTrack(InstrumentTrackCreateArgs),
    /// Apply a built-in or User Instrument to an Instrument Track.
    Apply(InstrumentApplyArgs),
    /// Read or update the assigned Instrument's MIDI note settings.
    Midi {
        #[command(subcommand)]
        command: InstrumentMidiCommand,
    },
    /// Clear the Instrument assignment from an Instrument Track.
    Clear(IdArg),
}

#[derive(Debug, Args)]
pub struct InstrumentTrackCreateArgs {
    /// Display name for the new Track.
    #[arg(long)]
    pub name: String,
    #[command(flatten)]
    pub source: InstrumentTrackSourceArgs,
}

#[derive(Debug, Args)]
#[group(id = "instrument-source", required = true, multiple = false)]
pub struct InstrumentTrackSourceArgs {
    /// Built-in or User Instrument ID; mutually exclusive with --plugin-path.
    #[arg(long)]
    pub instrument_id: Option<String>,
    /// VST3 instrument path; mutually exclusive with --instrument-id.
    #[arg(long)]
    pub plugin_path: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum InstrumentDefinitionCommand {
    /// Create a draft instrument definition, or forward all arguments to the bundled Sonalloy CLI when arguments are already supplied.
    ///
    /// Requires --data-root when creating a draft. Additional arguments and --help are forwarded
    /// opaquely to the bundled Sonalloy CLI rather than described by Riffra.
    Init(SonalloyArgs),
    /// Validate a Sonalloy instrument definition; arguments are forwarded to the bundled Sonalloy CLI.
    Validate(SonalloyArgs),
    /// Inspect a Sonalloy instrument definition; arguments are forwarded to the bundled Sonalloy CLI.
    Inspect(SonalloyArgs),
    /// Render instrument audio through the bundled Sonalloy renderer; arguments are forwarded opaquely.
    Render(SonalloyArgs),
    /// Audition instrument audio through the bundled Sonalloy renderer; arguments are forwarded opaquely.
    Audition(SonalloyArgs),
}

#[derive(Debug, Subcommand)]
pub enum InstrumentVst3Command {
    /// Load or replace a VST3 instrument; Live Hosts require a validated plugin in the catalog.
    Set(PluginPathArgs),
}

#[derive(Debug, Subcommand)]
pub enum InstrumentMidiCommand {
    /// Read current settings and notes outside their playable range.
    Get {
        /// Instrument Track ID.
        #[arg(long)]
        track_id: TrackId,
    },
    /// Replace the assigned Instrument's MIDI settings from inline JSON.
    Set {
        /// Instrument Track ID.
        #[arg(long)]
        track_id: TrackId,
        /// Complete settings object as inline JSON.
        #[arg(long)]
        settings_json: String,
    },
}

#[derive(Debug, Args)]
pub struct SonalloyArgs {
    /// Opaque arguments forwarded to the bundled Sonalloy CLI; use --help after the subcommand to see Sonalloy's own option list.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<OsString>,
}

#[derive(Debug, Args)]
pub struct InstrumentSaveArgs {
    /// Path to the Sonalloy definition JSON to save as a User Instrument.
    pub definition_path: PathBuf,
    /// Existing User Instrument ID to update: user:<canonical-lowercase-uuid>.
    /// Omit for a new automatically generated ID.
    #[arg(long)]
    pub instrument_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct InstrumentExportArgs {
    /// Id of the User Instrument to export, such as `user:<canonical-lowercase-uuid>`.
    #[arg(long)]
    pub instrument_id: String,
    /// Output path for the exported Instrument package.
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Debug, Args)]
pub struct InstrumentApplyArgs {
    /// Id of the Instrument Track that receives the Instrument.
    #[arg(long)]
    pub track_id: TrackId,
    /// Instrument id: `builtin:<preset-id>` for a built-in Instrument or `user:<canonical-lowercase-uuid>` for a User Instrument.
    /// Also available as instrument.apply in session apply batches.
    #[arg(long)]
    pub instrument_id: String,
}

#[derive(Debug, Args)]
#[group(id = "device-owner", required = true, multiple = false)]
pub struct DeviceOwnerArgs {
    /// Track ID owning the instrument or effect.
    #[arg(long)]
    pub track_id: Option<TrackId>,
    /// Group or Return ID owning the effect.
    #[arg(long)]
    pub bus_id: Option<String>,
    /// Select the Master effect chain.
    #[arg(long)]
    pub master: bool,
}

impl DeviceOwnerArgs {
    fn into_owner(self) -> Result<riffra_core::EffectOwner, String> {
        match (self.track_id, self.bus_id, self.master) {
            (Some(id), None, false) => Ok(riffra_core::EffectOwner::Track { id }),
            (None, Some(id), false) => Ok(riffra_core::EffectOwner::Bus { id }),
            (None, None, true) => Ok(riffra_core::EffectOwner::Master),
            _ => Err("select exactly one of --track-id, --bus-id, or --master".into()),
        }
    }
}

#[derive(Debug, Args)]
pub struct EffectAddArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// VST3 effect binary or bundle path.
    #[arg(
        long,
        conflicts_with_all = ["plugin_id", "native_type"],
        required_unless_present_any = ["plugin_id", "native_type"]
    )]
    pub plugin_path: Option<String>,
    /// Validated plugin ID from the current DataRoot catalog.
    #[arg(
        long,
        conflicts_with_all = ["plugin_path", "native_type"],
        required_unless_present_any = ["plugin_path", "native_type"]
    )]
    pub plugin_id: Option<String>,
    /// Native effect kind, such as `eq`, `compressor`, or `delay`; `score spec --topic effects` lists them.
    #[arg(
        long,
        conflicts_with_all = ["plugin_path", "plugin_id"],
        required_unless_present_any = ["plugin_path", "plugin_id"]
    )]
    pub native_type: Option<String>,
    /// Mode of a native effect that supports modes (e.g. `clean` for `compressor`).
    #[arg(long, requires = "native_type")]
    pub native_mode: Option<String>,
    /// Optional display name for a native effect.
    #[arg(long, requires = "native_type")]
    pub native_name: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum EffectCommand {
    /// Insert a VST3 or native effect into a Track, Bus, or Master chain.
    Add(EffectAddArgs),
    /// Remove one effect device from a Track, Bus, or Master chain.
    Remove(EffectRemoveArgs),
    /// Reorder the effect devices on a Track, Bus, or Master chain to the supplied id order.
    Reorder(EffectReorderArgs),
    /// Edit a native effect's mode or physical parameters.
    Native {
        #[command(subcommand)]
        command: NativeEffectCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum NativeEffectCommand {
    /// Apply one or more physical parameter values (or a same-family mode switch) in a single edit.
    Set(NativeEffectSetArgs),
}

#[derive(Debug, Args)]
pub struct NativeEffectSetArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the native effect device to update.
    #[arg(long)]
    pub device_id: DeviceId,
    /// JSON object of parameter IDs, listed by `score spec --topic effects`, to physical values (number, bool, or discrete label).
    #[arg(long)]
    pub params_json: String,
    /// Optional native effect kind from the built-in catalog (e.g. `eq`, `compressor`, or `delay`) when switching modes.
    #[arg(long)]
    pub native_type: Option<String>,
    /// Mode of a native effect that supports modes (e.g. `clean` for `compressor`).
    #[arg(long, requires = "native_type")]
    pub native_mode: Option<String>,
}

#[derive(Debug, Args)]
pub struct EffectRemoveArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the effect device to remove.
    #[arg(long)]
    pub device_id: DeviceId,
}

#[derive(Debug, Args)]
pub struct EffectReorderArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Comma-separated device ids in the desired order; mutually exclusive with --device-ids-json.
    #[arg(long, visible_alias = "device-id", value_delimiter = ',')]
    pub device_ids: Vec<DeviceId>,
    /// JSON array of device ids in the desired order as an alternative to --device-ids; the two cannot be combined.
    #[arg(long)]
    pub device_ids_json: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
    /// Bypass or unbypass one device on a Track.
    Bypass(DeviceBypassArgs),
    /// Inspect one device's identity and state; requires a running Riffra Host accessed with --attach.
    Inspect(DeviceInspectArgs),
    /// Read and write device parameters by index.
    Parameter {
        #[command(subcommand)]
        command: DeviceParameterCommand,
    },
}

#[derive(Debug, Args)]
pub struct DeviceBypassArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the device to bypass or unbypass.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Bypass state: true bypasses the device, false re-enables it; defaults to false when omitted.
    #[arg(long)]
    pub bypassed: Option<bool>,
}

#[derive(Debug, Args)]
pub struct DeviceParameterSetArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the device whose parameter is written.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Zero-based parameter index on the device.
    #[arg(long)]
    pub parameter_index: u32,
    /// New parameter value; values are clamped to the device's 0.0..=1.0 parameter range.
    #[arg(
        long,
        allow_hyphen_values = true,
        conflicts_with = "display",
        required_unless_present = "display"
    )]
    pub value: Option<f32>,
    /// Plugin display text; requires a running Host accessed with --attach.
    #[arg(
        long,
        allow_hyphen_values = true,
        conflicts_with = "value",
        required_unless_present = "value"
    )]
    pub display: Option<String>,
    /// Use the closest numeric display value supported by the plugin.
    #[arg(long, requires = "display", conflicts_with = "value")]
    pub nearest: bool,
}

#[derive(Debug, Subcommand)]
pub enum DeviceParameterCommand {
    /// List a device's parameters with their indices and current values; requires a running Riffra Host accessed with --attach.
    List(DeviceParameterListArgs),
    /// Read one device parameter by index; requires a running Riffra Host accessed with --attach.
    Get(DeviceParameterGetArgs),
    /// Write one device parameter by index.
    Set(DeviceParameterSetArgs),
}

#[derive(Debug, Args)]
pub struct DeviceInspectArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the device to inspect.
    #[arg(long)]
    pub device_id: DeviceId,
}

#[derive(Debug, Args)]
pub struct DeviceParameterListArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the device whose parameters are listed.
    #[arg(long)]
    pub device_id: DeviceId,
}

#[derive(Debug, Args)]
pub struct DeviceParameterGetArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the device whose parameter is read.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Zero-based parameter index on the device.
    #[arg(long)]
    pub parameter_index: u32,
}

#[derive(Debug, Subcommand)]
pub enum RuntimeProjectionCommand {
    /// Report the current runtime projection status; requires a running Riffra Host accessed with --attach.
    Get,
    /// Resubmit the current project state to the audio runtime; requires --attach and is unavailable in Safe Mode, which keeps the runtime projection offline.
    Retry,
}

#[derive(Debug, Subcommand)]
pub enum TransportCommand {
    /// Set the playback loop range.
    Loop {
        #[command(subcommand)]
        command: RangeCommand,
    },

    /// Start transport playback from the current position; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps playback offline.
    Play,
    /// Pause playback while retaining the current playhead and automation values.
    Pause,
    /// Stop transport playback; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps playback offline.
    Stop,
    /// Stop playback and return the playhead to the arrangement start; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps playback offline.
    GoToStart,
    /// Move the playhead to an absolute arrangement tick; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps playback offline.
    Seek(SeekArgs),
}

#[derive(Debug, Args)]
pub struct SeekArgs {
    /// Absolute arrangement position in timeline ticks; the project timebase defines ticks per beat.
    #[arg(long)]
    pub tick: u64,
}

#[derive(Debug, Subcommand)]
pub enum AuditionCommand {
    /// Play a revision of the active Project as an audition; requires a running Riffra Host accessed with --attach.
    Start(AuditionStartArgs),
    /// Stop auditioning and return to the current revision.
    Stop,
    /// Render a revision of the active Project to an audition file without playing it; requires a running Riffra Host accessed with --attach.
    Render(AuditionRenderArgs),
}

#[derive(Clone, Debug, Args)]
pub struct AuditionStartArgs {
    /// Revision to audition: a revision number, `head`, or `score-base`.
    #[arg(long, value_parser = revision_ref)]
    pub revision: RevisionRef,
    /// Range start as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation.
    #[arg(long, value_parser = musical_position)]
    pub start: MusicalPosition,
    /// Range end as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be after --start.
    #[arg(long, value_parser = musical_position)]
    pub end: MusicalPosition,
}

#[derive(Clone, Debug, Args)]
pub struct AuditionRenderArgs {
    /// Revision to render: a revision number, `head`, or `score-base`.
    #[arg(long, value_parser = revision_ref)]
    pub revision: RevisionRef,
}

#[derive(Debug, Subcommand)]
pub enum LiveMidiCommand {
    /// Send raw MIDI bytes to a Track's live output; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps MIDI output offline.
    Send(LiveMidiSendArgs),
    /// Send an all-notes-off panic to a Track's live output; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps MIDI output offline.
    Panic(IdArg),
}

#[derive(Debug, Args)]
pub struct LiveMidiSendArgs {
    /// Id of the Track that receives the live MIDI bytes.
    #[arg(long)]
    pub track_id: TrackId,
    /// Comma-separated MIDI status and data bytes, for example 144,60,100 for note-on on channel 1.
    #[arg(long, value_delimiter = ',')]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Subcommand)]
pub enum AudioCommand {
    /// Inspect or retry the audio projection.
    Projection {
        #[command(subcommand)]
        command: RuntimeProjectionCommand,
    },

    /// Report the live audio engine status; requires a running Riffra Host accessed with --attach.
    Status,
    /// Probe available audio devices; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps device probing offline.
    Probe,
    /// Probe channel counts for a specific driver and device pair; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps channel probing offline.
    ProbeChannels(AudioChannelsProbeArgs),
    /// Print audio engine diagnostics; requires a running Riffra Host accessed with --attach.
    ///
    /// A failure response from the Host is returned as structured JSON on stdout with a non-zero
    /// exit status.
    Diagnostics(AudioDiagnosticsArgs),
    /// Read or set the audio driver and device selection.
    Driver {
        #[command(subcommand)]
        command: AudioDriverCommand,
    },
    /// Recover a lost or failed audio device; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which isolates external audio devices.
    Recover,
    /// Reset the playing devices and release the mute engaged when the output exceeded +18 dBFS or was not a finite number; requires a running Riffra Host accessed with --attach.
    ResetOutputOverload,
    /// Retry audio runtime startup after a failed start; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which isolates external audio devices.
    StartupRetry,
}

#[derive(Debug, Args)]
pub struct AudioDiagnosticsArgs {
    /// Emit the machine-readable diagnostic object without the control envelope.
    #[arg(long)]
    pub json: bool,
    /// Include unstable lifecycle and graph details for focused debugging.
    #[arg(long)]
    pub debug: bool,
}

#[derive(Debug, Subcommand)]
pub enum AudioDriverCommand {
    /// Read the current audio driver preferences; requires a running Riffra Host accessed with --attach.
    Get,
    /// Set the audio driver, devices, sample rate, and buffer size; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which isolates external audio devices.
    Set(AudioDriverArgs),
}

#[derive(Debug, Args)]
pub struct AudioChannelsProbeArgs {
    /// Audio driver name to probe, such as the platform's default driver.
    #[arg(long)]
    pub driver: String,
    /// Input device name to probe on the driver.
    #[arg(long)]
    pub input_device: String,
    /// Output device name to probe on the driver.
    #[arg(long)]
    pub output_device: String,
}

#[derive(Debug, Args)]
pub struct AudioDriverArgs {
    /// Audio driver name to activate, such as the platform's default driver.
    #[arg(long)]
    pub driver: String,
    /// Input device name; omit to leave the current input selection unchanged.
    #[arg(long)]
    pub input_device: Option<String>,
    /// Zero-based input channel index to use; defaults to 0.
    #[arg(long, default_value_t = 0)]
    pub input_channel: u32,
    /// Output device name; omit to leave the current output selection unchanged.
    #[arg(long)]
    pub output_device: Option<String>,
    /// Sample rate in Hz; omit to keep the current rate.
    #[arg(long)]
    pub sample_rate: Option<u32>,
    /// Buffer size in frames; omit to keep the current size.
    #[arg(long)]
    pub buffer_size: Option<u32>,
}

#[derive(Debug, Subcommand)]
pub enum RecordCommand {
    /// Set the recording punch range.
    Punch {
        #[command(subcommand)]
        command: RangeCommand,
    },

    /// Start recording into a new take; requires a running Riffra Host accessed with --attach and is unavailable in Safe Mode, which keeps recording input offline.
    Start(RecordStartArgs),
    /// Stop recording and finalize the current take; requires a running Riffra Host accessed with --attach.
    Stop,
    /// Report the current recording status; requires a running Riffra Host accessed with --attach.
    Status,
    /// List recorded takes with an optional free-text query; requires a running Riffra Host accessed with --attach.
    List(RecordListArgs),
    /// Rename one recorded take; requires a running Riffra Host accessed with --attach.
    Rename(RecordRenameArgs),
    /// Archive one recorded take; requires a running Riffra Host accessed with --attach.
    Archive(RecordIdArgs),
    /// Promote one recorded take to be the active take for its slot; requires a running Riffra Host accessed with --attach.
    Promote(RecordIdArgs),
    /// Attach or update a tag or note on one recorded take; requires a running Riffra Host accessed with --attach.
    Tag(RecordTagArgs),
    /// Delete one recorded take; requires a running Riffra Host accessed with --attach.
    Delete(RecordIdArgs),
    /// List duplicate recorded takes; requires a running Riffra Host accessed with --attach.
    Duplicates,
}

#[derive(Debug, Args)]
pub struct RecordStartArgs {
    /// Existing recording session id to continue with another take; omit to start a new recording session.
    #[arg(long)]
    pub recording_session_id: Option<RecordingSessionId>,
}

#[derive(Debug, Args)]
pub struct RecordListArgs {
    /// Free-text query matched against take names and notes; omit to list all takes.
    #[arg(long)]
    pub query: Option<String>,
}

#[derive(Debug, Args)]
pub struct RecordIdArgs {
    /// Id of the recorded take.
    #[arg(long)]
    pub id: String,
}

#[derive(Debug, Args)]
pub struct RecordRenameArgs {
    /// Id of the recorded take to rename.
    #[arg(long)]
    pub id: String,
    /// New display name for the take.
    #[arg(long)]
    pub new_name: String,
}

#[derive(Debug, Args)]
pub struct RecordTagArgs {
    /// Id of the recorded take to tag.
    #[arg(long)]
    pub id: String,
    /// Tag to attach; omit to leave tags unchanged.
    #[arg(long)]
    pub tag: Option<String>,
    /// Free-form note to attach; omit to leave notes unchanged.
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Debug, Args)]
pub struct LibrarySearchArgs {
    /// Free-text search query matched against Asset metadata.
    #[arg(long)]
    pub query: String,
}

#[derive(Debug, Args)]
pub struct LibraryAssetUpdateArgs {
    /// Id of the library Asset to update.
    #[arg(long)]
    pub id: String,
    /// New tag value; omit to leave the tag unchanged.
    #[arg(long)]
    pub tag: Option<String>,
    /// New note value; omit to leave the note unchanged.
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Debug, Args)]
pub struct LibraryIdArgs {
    /// Id of the library Asset whose relations are read.
    #[arg(long)]
    pub id: String,
}

#[derive(Debug, Subcommand)]
pub enum AnalysisCommand {
    /// Analyze WAV waveform, RMS, peak, and correlation synchronously; requires --attach.
    Inspect(AnalysisInspectArgs),
    /// Measure existing WAVs asynchronously; returns a Job for job wait (--attach required).
    Measure(AnalysisMeasureArgs),
    /// Measure RMS and sample peak on a saved Render's musical grid.
    Levels(AnalysisLevelsArgs),
}

#[derive(Debug, Args)]
pub struct AnalysisLevelsArgs {
    /// `renderId` of a Render, as its job result or `render list` reports it.
    #[arg(long)]
    pub render_id: String,
    /// Grid as a fraction of a whole note, for example 1/16.
    #[arg(long)]
    pub grid: String,
    /// Optional start position in bar:beat notation.
    #[arg(long)]
    pub start: Option<String>,
    /// Optional exclusive end position in bar:beat notation.
    #[arg(long)]
    pub end: Option<String>,
    /// Select master, mixdown, track:<id>, track-source:<id>, bus:<id>, effect-input:<id>, or effect-output:<id>; omit to measure every source.
    #[arg(long)]
    pub source: Option<String>,
    /// Wait for the Job to finish; failure or cancellation exits non-zero (requires --attach).
    #[arg(long)]
    pub wait: bool,
}

#[derive(Debug, Args)]
pub struct AnalysisMeasureArgs {
    /// JSON object: exactly one of renderId or nonempty paths, and nonempty ranges.
    /// Each range has optional name, finite startSeconds >= 0, and endSeconds > startSeconds
    /// within every WAV's duration. Ranges are half-open, may overlap, and retain input order.
    #[arg(long)]
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct AnalysisInspectArgs {
    /// Id of an already imported Asset to analyze; mutually exclusive with --path.
    #[arg(long)]
    pub asset_id: Option<String>,
    /// File path to analyze without pre-importing it; mutually exclusive with --asset-id.
    #[arg(long)]
    pub path: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum PluginCommand {
    /// Read the discovered VST3 plugin catalog.
    Catalog {
        #[command(subcommand)]
        command: PluginCatalogCommand,
    },
    /// Scan VST3 plugins and return a report, or a Job with --background; requires --attach and is unavailable in Safe Mode.
    Scan(PluginScanArgs),
    /// List, read, and set presets on a plugin device.
    Preset {
        #[command(subcommand)]
        command: PluginPresetCommand,
    },
    /// Save and load a plugin device's full state to and from disk.
    State {
        #[command(subcommand)]
        command: PluginStateCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum PluginCatalogCommand {
    /// List the discovered VST3 plugin catalog; requires a running Riffra Host accessed with --attach.
    List,
    /// Mark a catalog plugin as synthesizing in wall-clock time, so any render whose signal path loads it runs at 1.0x after the warm-up, or clear the mark with --off; requires --attach. A scan keeps the mark.
    Realtime(PluginRealtimeArgs),
    /// Mark a catalog plugin as singing from the score in its own state, so Tracks hosting it send it no MIDI clip notes, or clear the mark with --off; requires --attach. The notes stay in the Project. A scan keeps the mark. Open the Project again or run `audio projection retry` to apply it to playback.
    OwnScore(PluginOwnScoreArgs),
}

#[derive(Debug, Args)]
pub struct PluginOwnScoreArgs {
    /// Plugin ID from `plugin catalog list`.
    #[arg(long)]
    pub plugin_id: String,
    /// Send MIDI clip notes to the plugin again.
    #[arg(long)]
    pub off: bool,
}

#[derive(Debug, Args)]
pub struct PluginRealtimeArgs {
    /// Plugin ID from `plugin catalog list`.
    #[arg(long)]
    pub plugin_id: String,
    /// Seconds (0 to 60) the plugin is processed before the render starts.
    #[arg(long, conflicts_with = "off", required_unless_present = "off")]
    pub warm_up_seconds: Option<f64>,
    /// Render the plugin as fast as possible again.
    #[arg(long)]
    pub off: bool,
}

#[derive(Debug, Args)]
pub struct PluginPathArgs {
    /// Id of the Track that hosts the plugin device.
    #[arg(long)]
    pub track_id: TrackId,
    /// Filesystem path of the VST3 plugin to load.
    #[arg(
        long,
        conflicts_with = "plugin_id",
        required_unless_present = "plugin_id"
    )]
    pub plugin_path: Option<String>,
    /// Validated plugin ID from the current DataRoot catalog.
    #[arg(
        long,
        conflicts_with = "plugin_path",
        required_unless_present = "plugin_path"
    )]
    pub plugin_id: Option<String>,
}

#[derive(Debug, Args)]
pub struct PluginScanArgs {
    /// Start a background Job instead of waiting for the scan report.
    #[arg(long)]
    pub background: bool,
    /// Directory to scan for VST3 plugins; omit to scan the platform default plugin root.
    #[arg(long)]
    pub path: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum PluginPresetCommand {
    /// List a plugin device's presets; requires a running Riffra Host accessed with --attach.
    List(PluginDeviceArgs),
    /// Read a plugin device's current preset; requires a running Riffra Host accessed with --attach.
    Get(PluginDeviceArgs),
    /// Set a plugin device's preset by name or index; requires a running Riffra Host accessed with --attach.
    Set(PluginPresetSetArgs),
}

#[derive(Debug, Subcommand)]
pub enum PluginStateCommand {
    /// Read a plugin device's full state and write it to an output file; requires a running Riffra Host accessed with --attach.
    Save(PluginStateSaveArgs),
    /// Load a plugin device's full state from a JSON file; requires a running Riffra Host accessed with --attach.
    Load(PluginStateLoadArgs),
    /// Import saved VST3 state into the Project.
    ///
    /// The state must match the assigned VST3. Works in Standalone and Live Host modes.
    /// Batch command: plugin.state.import.
    Import(PluginStateImportArgs),
    /// Show the decoded structure of a JUCE plugin's live state; requires --attach.
    Inspect(PluginDeviceArgs),
    /// Read one value from a JUCE plugin's live state; requires --attach.
    Read(PluginStateReadArgs),
    /// Edit values in a JUCE plugin's live state as one replacement; requires --attach.
    Patch(PluginStatePatchArgs),
}

#[derive(Debug, Args)]
pub struct PluginDeviceArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the plugin device.
    #[arg(long)]
    pub device_id: DeviceId,
}

#[derive(Debug, Args)]
pub struct PluginPresetSetArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the plugin device whose preset is set.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Preset name to activate; mutually exclusive with --preset-index, and exactly one of the two is required.
    #[arg(long)]
    pub preset: Option<String>,
    /// Zero-based preset index to activate; mutually exclusive with --preset, and exactly one of the two is required.
    #[arg(long)]
    pub preset_index: Option<u32>,
}

#[derive(Debug, Args)]
pub struct PluginStateSaveArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the plugin device whose state is saved.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Output path for the pretty-printed state JSON.
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Debug, Args)]
pub struct PluginStateLoadArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the plugin device whose state is replaced.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Path to the state JSON file to load.
    #[arg(long)]
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct PluginStateImportArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Device ID for an effect; omit to select the Track instrument.
    #[arg(long)]
    pub device_id: Option<DeviceId>,
    /// State JSON previously saved by plugin state save.
    #[arg(long)]
    pub file: PathBuf,
}

#[derive(Debug, Args)]
pub struct PluginStateReadArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the plugin device to read.
    #[arg(long)]
    pub device_id: DeviceId,
    /// ValueTree path such as PROJECT/Slot[1]/Level; omit for the whole state.
    #[arg(long)]
    pub path: Option<String>,
    /// Path below the root of the XML held at --path, such as Part0/Name or Part0/@id.
    #[arg(long)]
    pub xml_path: Option<String>,
    /// Write the text, XML, or tree JSON to this file instead of the response.
    #[arg(long)]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct PluginStatePatchArgs {
    #[command(flatten)]
    pub owner: DeviceOwnerArgs,
    /// Id of the plugin device to edit.
    #[arg(long)]
    pub device_id: DeviceId,
    /// Property holding the XML edited by --xml-set; omit for an XML component.
    #[arg(long, requires = "xml_set")]
    pub path: Option<String>,
    /// PATH=VALUE property assignment; VALUE is converted to the property's type. Repeatable.
    #[arg(
        long = "set",
        value_name = "PATH=VALUE",
        conflicts_with = "operations_file"
    )]
    pub set: Vec<String>,
    /// PATH=FILE replacement of the whole text or XML document held by a property. Repeatable.
    #[arg(
        long = "set-file",
        value_name = "PATH=FILE",
        conflicts_with = "operations_file"
    )]
    pub set_file: Vec<String>,
    /// XMLPATH=VALUE assignment inside the XML at --path; a missing last element is appended. Repeatable.
    #[arg(
        long = "xml-set",
        value_name = "XMLPATH=VALUE",
        conflicts_with = "operations_file"
    )]
    pub xml_set: Vec<String>,
    /// JSON array of plugin.state.patch operations, for setTree and multiple XML documents.
    #[arg(long)]
    pub operations_file: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
pub enum MissingCommand {
    /// List missing Assets and plugins referenced by the project; requires a running Riffra Host accessed with --attach.
    List,
    /// Relink a missing Asset to a new file path.
    Relink(MissingRelinkArgs),
    /// Disable a missing plugin device so the project can open without it.
    DisablePlugin(DeviceIdArg),
    /// Replace a missing plugin device with a different plugin path.
    ReplacePlugin(MissingPluginReplaceArgs),
}

#[derive(Debug, Args)]
pub struct MissingRelinkArgs {
    /// Id of the missing Asset to relink.
    #[arg(long)]
    pub asset_id: String,
    /// New filesystem path for the Asset.
    #[arg(long)]
    pub new_path: String,
}

#[derive(Debug, Args)]
pub struct DeviceIdArg {
    /// Id of the plugin device.
    #[arg(long)]
    pub device_id: DeviceId,
}

#[derive(Debug, Args)]
pub struct MissingPluginReplaceArgs {
    /// Id of the missing plugin device to replace.
    #[arg(long)]
    pub device_id: DeviceId,
    /// New filesystem path of the replacement VST3 plugin.
    #[arg(long)]
    pub new_path: String,
}

#[derive(Debug, Subcommand)]
pub enum RenderCommand {
    /// Read or update render settings.
    Settings {
        #[command(subcommand)]
        command: MixdownCommand,
    },

    /// Render the mix, or one Track, to a WAV.
    ///
    /// --range selects `entire-arrangement` (default) or `loop-range`. Supplying --start and --end
    /// together performs a time-selection render of that arrangement-absolute musical range and
    /// cannot be combined with `loop-range`; --start and --end must be provided together. --track-id
    /// renders only that Track as a stem. --normalize applies peak normalization to 0.98 of full
    /// scale. Success returns a Job; use --wait to return its terminal state, or `job wait` to
    /// follow it later. `job wait` without --timeout-ms waits until a terminal state.
    /// --output copies the completed WAV to an absolute path without replacing an existing file.
    /// --render-mode overrides the Project's Mixdown setting for this Job only.
    Start(RenderStartArgs),
    /// Render several Tracks to aligned WAV stems.
    ///
    /// Exactly one of --all-tracks or --track-id is required. --all-tracks
    /// skips Tracks without unmuted Clips; explicit IDs must be unique and
    /// refer to Tracks with renderable Clips. Range options match render start.
    Stems(RenderStemsArgs),
    /// Re-render the mix from a stems Render with level changes, without loading the Tracks' plugins.
    ///
    /// Each stem of --render-id replaces its Track as audio, and the Track keeps its Group Bus, Sends,
    /// Sidechain routes, and the Buses and Master keep their processing, so the result is
    /// measured like `render start` and appears in the Render history. Gain and pan are applied on
    /// top of what the stem already contains. Without --track and --pan the stems play as rendered
    /// through the current Buses, Sends, and Master.
    /// The remix is an approximation of a full render: a Send taken before the fader follows the
    /// changed gain, a changed pan acts as a balance on the already panned stem, and Sidechain
    /// sources are the post-fader stems. Stems rendered from the middle of the song lack the reverb
    /// tails and dynamics state from before their range. Nothing is saved to the Project.
    Remix(RenderRemixArgs),
    /// Render the mix, Tracks, Buses, and effect inputs and outputs to separate WAVs in one pass.
    Capture(RenderCaptureArgs),
    /// Copy a completed Render to a WAV path, or copy all its WAVs and `render.json` to a directory.
    Export(RenderExportArgs),
    /// List Renders stored in the managed Render history.
    List,
    /// Delete a Render after checking every known project, recording, and Asset reference.
    Delete(RenderDeleteArgs),
}

#[derive(Debug, Args)]
pub struct RenderStartArgs {
    /// Wait for the Job to finish; failure or cancellation exits non-zero (requires --attach).
    #[arg(long)]
    pub wait: bool,
    /// Render range: `entire-arrangement` (default) or `loop-range`; supplying --start and --end switches to a time-selection render, which cannot be combined with `loop-range`.
    #[arg(long, default_value = "entire-arrangement", value_parser = ["entire-arrangement", "loop-range"])]
    pub range: String,
    /// Time-selection start as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be provided together with --end.
    #[arg(long)]
    pub start: Option<String>,
    /// Time-selection end as an arrangement-absolute musical position in bar:beat or bar:beat+fraction notation; must be provided together with --start.
    #[arg(long)]
    pub end: Option<String>,
    /// Score section name to render; requires --occurrence and cannot be combined with --start, --end, or --range loop-range.
    #[arg(long)]
    pub section: Option<String>,
    /// One-based occurrence of --section among Score regions with the same name.
    #[arg(long)]
    pub occurrence: Option<u32>,
    /// Peak-normalize the rendered audio to 0.98 of full scale; defaults to false when omitted.
    #[arg(long)]
    pub normalize: Option<bool>,
    /// Force the pacing for inspection. Without it Riffra decides from the plugins the rendered signal path loads: real-time (1.0x, with the longest warm-up) when the plugin catalog marks one of them as synthesizing in wall-clock time (`plugin catalog realtime`), otherwise as fast as possible. `offline` on such a path is rejected; the result's `pacing` reports the mode, warm-up, and plugins.
    #[arg(long, value_parser = ["offline", "realtime"])]
    pub render_mode: Option<String>,
    /// Render only this Track as a stem instead of the full mix.
    #[arg(long)]
    pub track_id: Option<TrackId>,
    /// Copy the completed WAV to this path without replacing an existing file; missing parent directories are created.
    #[arg(long = "output", short = 'o')]
    pub output_path: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct RenderStemsArgs {
    /// Wait for the Job to finish; failure or cancellation exits non-zero (requires --attach).
    #[arg(long)]
    pub wait: bool,
    /// Render each Track that contains at least one unmuted Clip.
    #[arg(long)]
    pub all_tracks: bool,
    /// Tracks to render, comma-separated or repeated; cannot be combined with --all-tracks.
    #[arg(long, visible_alias = "track-ids", value_delimiter = ',')]
    pub track_id: Vec<TrackId>,
    /// Render range: `entire-arrangement` (default) or `loop-range`; supplying --start and --end switches to a time-selection render.
    #[arg(long, default_value = "entire-arrangement", value_parser = ["entire-arrangement", "loop-range"])]
    pub range: String,
    /// Time-selection start as an arrangement-absolute musical position; must be provided together with --end.
    #[arg(long)]
    pub start: Option<String>,
    /// Time-selection end as an arrangement-absolute musical position; must be provided together with --start.
    #[arg(long)]
    pub end: Option<String>,
    /// Score section name to render; requires --occurrence and cannot be combined with --start, --end, or --range loop-range.
    #[arg(long)]
    pub section: Option<String>,
    /// One-based occurrence of --section among Score regions with the same name.
    #[arg(long)]
    pub occurrence: Option<u32>,
    /// Copy completed stem WAVs and `render.json` to this directory without replacing files.
    #[arg(long = "output", short = 'o')]
    pub output_directory: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct RenderRemixArgs {
    /// Wait for the Job to finish; failure or cancellation exits non-zero (requires --attach).
    #[arg(long)]
    pub wait: bool,
    /// `renderId` of a stems Render, as its job result or `render list` reports it.
    #[arg(long)]
    pub render_id: String,
    /// Gain change in dB for a Track, comma-separated or repeated.
    #[arg(long = "track", value_name = "TRACK_ID=DB", value_delimiter = ',')]
    pub tracks: Vec<String>,
    /// Balance from -1 to 1 for a Track, applied to its already panned stem, comma-separated or repeated.
    #[arg(long = "pan", value_name = "TRACK_ID=PAN", value_delimiter = ',')]
    pub pans: Vec<String>,
    /// Copy the completed WAV to this path without replacing an existing file; missing parent directories are created.
    #[arg(long = "output", short = 'o')]
    pub output_path: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct RenderCaptureArgs {
    /// Wait for the Job to finish; failure or cancellation exits non-zero (requires --attach).
    #[arg(long)]
    pub wait: bool,
    /// Capture every Track output, including Tracks that stay silent; cannot be combined with --track-id.
    #[arg(long)]
    pub all_tracks: bool,
    /// Track outputs after their effects, fader, and pan, comma-separated or repeated.
    #[arg(long, visible_alias = "track-ids", value_delimiter = ',')]
    pub track_id: Vec<TrackId>,
    /// Signal entering a Track's effect chain: its instrument or Clips. Processed recordings join after the effects and are not part of it. Comma-separated or repeated.
    #[arg(long, value_name = "TRACK_ID", value_delimiter = ',')]
    pub track_source: Vec<TrackId>,
    /// Capture every Group and Return output; cannot be combined with --bus-id.
    #[arg(long)]
    pub all_buses: bool,
    /// Group or Return outputs to capture, comma-separated or repeated.
    #[arg(long, visible_alias = "bus-ids", value_delimiter = ',')]
    pub bus_id: Vec<String>,
    /// Include the final Master output.
    #[arg(long)]
    pub master: bool,
    /// Main input one effect receives, before it processes it; compare with --effect-output to judge what the effect changes. Comma-separated or repeated.
    #[arg(long, value_name = "DEVICE_ID", value_delimiter = ',')]
    pub effect_input: Vec<DeviceId>,
    /// Output of one effect, before the fader of the Track, Bus, or Master that owns it; comma-separated or repeated.
    #[arg(long, value_name = "DEVICE_ID", value_delimiter = ',')]
    pub effect_output: Vec<DeviceId>,
    /// Record the gain reduction of one compressor, gate, or limiter as a JSON time series beside the WAVs; comma-separated or repeated.
    #[arg(long, value_name = "DEVICE_ID", value_delimiter = ',')]
    pub gain_reduction: Vec<DeviceId>,
    /// Record the gain reduction of every active effect that reports it, to find where dynamics work too hard or not at all; cannot be combined with --gain-reduction.
    #[arg(long)]
    pub all_gain_reductions: bool,
    /// Render the entire arrangement or the enabled loop range.
    #[arg(long, default_value = "entire-arrangement", value_parser = ["entire-arrangement", "loop-range"])]
    pub range: String,
    /// Inclusive time-selection start in bar:beat notation; requires --end.
    #[arg(long)]
    pub start: Option<String>,
    /// Exclusive time-selection end in bar:beat notation; requires --start.
    #[arg(long)]
    pub end: Option<String>,
    /// Score section name to capture; requires --occurrence and cannot be combined with --start, --end, or --range loop-range.
    #[arg(long)]
    pub section: Option<String>,
    /// One-based occurrence of --section among Score regions with the same name.
    #[arg(long)]
    pub occurrence: Option<u32>,
    /// Copy the completed files and `render.json` to this directory, creating it when missing and never replacing files.
    #[arg(long = "output", short = 'o')]
    pub output_directory: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct RenderExportArgs {
    /// `renderId` of a Render, as its job result or `render list` reports it.
    #[arg(long)]
    pub render_id: String,
    /// Absolute or working-directory-relative WAV path, or a directory for stems or captures; missing directories are created.
    #[arg(long = "output", short = 'o')]
    pub output_path: PathBuf,
}

#[derive(Debug, Args)]
pub struct RenderDeleteArgs {
    /// `renderId` of a Render, as its job result or `render list` reports it.
    #[arg(long)]
    pub render_id: String,
}

#[derive(Debug, Subcommand)]
pub enum JobCommand {
    /// Read one background Job's state by id; requires a running Riffra Host accessed with --attach.
    Get(JobLookupArgs),
    /// Cancel one background Job by id; requires a running Riffra Host accessed with --attach.
    Cancel(JobIdArgs),
    /// Poll a background Job until it reaches a terminal state; requires --attach and cannot be combined with --data-root.
    ///
    /// Without --timeout-ms the wait continues until the Job is completed, failed, or cancelled.
    /// A terminal Host failure is returned as structured JSON on stdout with a non-zero exit status.
    Wait(JobWaitArgs),
}

#[derive(Debug, Args)]
pub struct JobIdArgs {
    /// Id of the background Job.
    #[arg(long)]
    pub id: String,
}

#[derive(Debug, Args)]
pub struct JobLookupArgs {
    /// Id of the background Job (or use --id).
    #[arg(
        value_name = "JOB_ID",
        required_unless_present = "id",
        conflicts_with = "id"
    )]
    pub job_id: Option<String>,
    /// Id of the background Job.
    #[arg(long, required_unless_present = "job_id")]
    pub id: Option<String>,
}

impl JobLookupArgs {
    pub fn id(&self) -> &str {
        self.job_id
            .as_deref()
            .or(self.id.as_deref())
            .expect("clap requires a job ID")
    }

    pub fn into_id(self) -> String {
        self.job_id.or(self.id).expect("clap requires a job ID")
    }
}

#[derive(Debug, Args)]
pub struct JobWaitArgs {
    #[command(flatten)]
    pub job: JobLookupArgs,
    /// Maximum time to wait in milliseconds; omit to wait until the Job reaches a terminal state.
    #[arg(long)]
    pub timeout_ms: Option<u64>,
}

/// Why the CLI could not build a Control Command from its arguments.
#[derive(Debug)]
pub enum RequestError {
    /// The arguments are inconsistent; reported as a local CLI failure.
    Usage(String),
    /// A supplied value does not decode into its params field; reported like
    /// a Host's params error, with the field's JSON pointer.
    Params(CommandDecodeError),
}

impl From<String> for RequestError {
    fn from(message: String) -> Self {
        Self::Usage(message)
    }
}

impl From<&str> for RequestError {
    fn from(message: &str) -> Self {
        Self::Usage(message.to_owned())
    }
}

impl From<CommandDecodeError> for RequestError {
    fn from(error: CommandDecodeError) -> Self {
        Self::Params(error)
    }
}

impl Cli {
    pub fn request(self) -> Result<ControlCommand, RequestError> {
        let command = self
            .command
            .ok_or_else(|| "a command is required unless --interactive is used".to_string())?;
        let mut command = command_request(command)?;
        client::prepare_command(&mut command)?;
        Ok(command)
    }

    pub(crate) fn plugin_state_save_output(&self) -> Option<PathBuf> {
        match self.command.as_ref() {
            Some(CliCommand::Plugin {
                command:
                    PluginCommand::State {
                        command: PluginStateCommand::Save(args),
                    },
            }) => Some(args.output.clone()),
            _ => None,
        }
    }

    pub(crate) fn plugin_state_read_output(&self) -> Option<PathBuf> {
        match self.command.as_ref() {
            Some(CliCommand::Plugin {
                command:
                    PluginCommand::State {
                        command: PluginStateCommand::Read(args),
                    },
            }) => args.output.clone(),
            _ => None,
        }
    }

    pub(crate) fn audio_diagnostics_options(&self) -> Option<(bool, bool)> {
        match self.command.as_ref() {
            Some(CliCommand::Audio {
                command: AudioCommand::Diagnostics(args),
            }) => Some((args.json, args.debug)),
            _ => None,
        }
    }

    pub(crate) fn batch_operation_lines(&self) -> Result<Option<Vec<usize>>, String> {
        let Some(CliCommand::Session {
            command: SessionCommand::Apply(args),
        }) = self.command.as_ref()
        else {
            return Ok(None);
        };
        let contents = fs::read_to_string(&args.file)
            .map_err(|error| format!("session apply file could not be read: {error}"))?;
        Ok(Some(
            contents
                .lines()
                .enumerate()
                .filter_map(|(index, line)| (!line.trim().is_empty()).then_some(index + 1))
                .collect(),
        ))
    }
}

fn command_request(command: CliCommand) -> Result<ControlCommand, RequestError> {
    let empty = EmptyParams {};
    Ok(match command {
        CliCommand::Serve(_) => {
            return Err("serve is a process mode and cannot be used as a one-shot command".into());
        }
        CliCommand::Mcp => {
            return Err("mcp is a process mode and cannot be used as a one-shot command".into());
        }
        CliCommand::Web(_) => {
            return Err("web is a process mode and cannot be used as a one-shot command".into());
        }
        CliCommand::Host { command } => match command {
            HostCommand::List => {
                return Err("host list is handled locally by the CLI".into());
            }
            HostCommand::Status => Runtime::HostStatus(empty).into(),
            HostCommand::Shutdown => Runtime::HostShutdown(empty).into(),
        },
        CliCommand::Session { command } => match command {
            SessionCommand::Get => Canonical::SessionGet(empty).into(),
            SessionCommand::Inspect(args) => Canonical::SessionInspect(SessionInspectionQuery {
                start: optional_text("/start", args.start)?,
                end: optional_text("/end", args.end)?,
                track_id: args.track_id,
            })
            .into(),
            SessionCommand::Apply(args) => session_apply(args)?,
            SessionCommand::Settings { command } => match command {
                SessionSettingsCommand::Update(args) => {
                    Canonical::SessionSettingsUpdate(SessionSettingsPatch {
                        mixdown: None,
                        render: None,
                        project_name: None,
                        master_db: args.master_db,
                        loop_enabled: args.loop_enabled,
                        count_in_beats: args.count_in_beats,
                        metronome_enabled: args.metronome_enabled,
                        metronome_sound: optional_text("/metronomeSound", args.metronome_sound)?,
                        note: args.note,
                    })
                    .into()
                }
            },
        },
        CliCommand::History { command } => match command {
            HistoryCommand::List => Canonical::HistoryList(empty).into(),
            HistoryCommand::Diff(args) => Canonical::HistoryDiff(HistoryDiffParams {
                from: args.from,
                to: args.to,
            })
            .into(),
            HistoryCommand::Restore(args) => Canonical::HistoryRestore(HistoryRestoreParams {
                revision: args.revision,
            })
            .into(),
            HistoryCommand::Undo => Canonical::Undo(empty).into(),
            HistoryCommand::Redo => Canonical::Redo(empty).into(),
        },
        CliCommand::Track { command } => match command {
            TrackCommand::ExternalAudioInput { command } => match command {
                ExternalAudioInputCommand::Set {
                    track_id,
                    source_track_ids,
                } => Canonical::TrackExternalAudioInputSet(TrackExternalAudioInputSetParams {
                    track_id,
                    source_track_ids,
                })
                .into(),
                ExternalAudioInputCommand::Clear(args) => {
                    Canonical::TrackExternalAudioInputClear(track_id(args)).into()
                }
            },
            TrackCommand::List => Canonical::TrackList(empty).into(),
            TrackCommand::Add(args) => Canonical::TrackAdd(TrackAddParams {
                name: args.name,
                kind: text("/kind", args.kind)?,
            })
            .into(),
            TrackCommand::Update(args) => Canonical::TrackUpdate(TrackUpdateParams {
                pan_law: optional_text("/panLaw", args.pan_law)?,
                track_id: args.track_id,
                name: args.name,
                gain_db: args.gain_db,
                pan: args.pan,
                muted: args.muted,
                solo: args.solo,
                armed: args.armed,
                monitoring: optional_text("/monitoring", args.monitoring)?,
                color: args.color,
            })
            .into(),
            TrackCommand::Remove(args) => Canonical::TrackRemove(track_id(args)).into(),
            TrackCommand::Duplicate(args) => Canonical::TrackDuplicate(track_id(args)).into(),
            TrackCommand::Reorder(args) => Canonical::TrackReorder(TrackReorderParams {
                track_id: args.track_id,
                target_index: args.target_index,
            })
            .into(),
            TrackCommand::AudioInput { command } => match command {
                AudioInputCommand::Set(args) => Canonical::TrackAudioInputSet(AudioInputParams {
                    track_id: args.track_id,
                    channel_index: args.channel_index,
                })
                .into(),
                AudioInputCommand::Clear(args) => {
                    Canonical::TrackAudioInputClear(track_id(args)).into()
                }
            },
            TrackCommand::MidiInput { command } => match command {
                MidiInputCommand::Set(args) => Canonical::TrackMidiInputSet(MidiInputParams {
                    track_id: args.track_id,
                    device_id: args.device_id,
                    channel: args.channel,
                })
                .into(),
                MidiInputCommand::Clear(args) => {
                    Canonical::TrackMidiInputClear(track_id(args)).into()
                }
            },
        },
        CliCommand::Mixer { command } => match command {
            MixerCommand::Get => Canonical::MixerGet(empty).into(),
            MixerCommand::Output {
                command: MixerOutputCommand::Set { track_id, bus_id },
            } => Canonical::TrackOutputSet(TrackOutputParams { track_id, bus_id }).into(),
            MixerCommand::Bus { command } => match command {
                MixBusCommand::List => Canonical::MixBusList(empty).into(),
                MixBusCommand::Add { name, kind } => Canonical::MixBusAdd(MixBusAddParams {
                    name,
                    kind: decode_params(Value::String(kind))?,
                })
                .into(),
                MixBusCommand::Update { bus_id, patch_json } => {
                    Canonical::MixBusUpdate(MixBusUpdateParams {
                        bus_id,
                        patch: decode_params(json_argument("patch-json", &patch_json)?)?,
                    })
                    .into()
                }
                MixBusCommand::Remove { bus_id } => {
                    Canonical::MixBusRemove(MixBusIdParams { bus_id }).into()
                }
            },
            MixerCommand::Send { command } => match command {
                SendCommand::List => Canonical::SendList(empty).into(),
                SendCommand::Add {
                    track_id,
                    return_bus_id,
                    level_db,
                    pre_fader,
                } => Canonical::SendAdd(SendAddParams {
                    track_id,
                    return_bus_id,
                    level_db,
                    position: if pre_fader {
                        riffra_core::SendPosition::PreFader
                    } else {
                        riffra_core::SendPosition::PostFader
                    },
                })
                .into(),
                SendCommand::Update {
                    send_id,
                    patch_json,
                } => Canonical::SendUpdate(SendUpdateParams {
                    send_id,
                    patch: decode_params(json_argument("patch-json", &patch_json)?)?,
                })
                .into(),
                SendCommand::Remove { send_id } => {
                    Canonical::SendRemove(SendIdParams { send_id }).into()
                }
            },
            MixerCommand::Sidechain { command } => match command {
                SidechainCommand::List => Canonical::SidechainSendList(empty).into(),
                SidechainCommand::Add {
                    source_track_id,
                    target_device_id,
                    level_db,
                    pre_fader,
                } => Canonical::SidechainSendAdd(SidechainSendAddParams {
                    source_track_id,
                    target_device_id,
                    level_db,
                    position: if pre_fader {
                        riffra_core::SendPosition::PreFader
                    } else {
                        riffra_core::SendPosition::PostFader
                    },
                })
                .into(),
                SidechainCommand::Update {
                    sidechain_send_id,
                    patch_json,
                } => Canonical::SidechainSendUpdate(SidechainSendUpdateParams {
                    sidechain_send_id,
                    patch: decode_params(json_argument("patch-json", &patch_json)?)?,
                })
                .into(),
                SidechainCommand::Remove { sidechain_send_id } => {
                    Canonical::SidechainSendRemove(SidechainSendIdParams { sidechain_send_id })
                        .into()
                }
            },
        },
        CliCommand::Music { command } => match command {
            MusicCommand::Marker { command } => match command {
                MarkerCommand::Add(args) => Canonical::MarkerAdd(MarkerAddParams {
                    name: args.name,
                    position: text("/position", args.position)?,
                })
                .into(),
                MarkerCommand::Update(args) => Canonical::MarkerUpdate(MarkerUpdateParams {
                    marker_id: args.marker_id,
                    name: args.name,
                    position: optional_text("/position", args.position)?,
                })
                .into(),
                MarkerCommand::Remove(args) => Canonical::MarkerRemove(MarkerIdParams {
                    marker_id: args.marker_id,
                })
                .into(),
            },
            MusicCommand::Timebase { command } => match command {
                TimebaseCommand::GetMap => Canonical::TimebaseGetMap(EmptyParams {}).into(),
                TimebaseCommand::SetMap { map_json } => {
                    Canonical::TimebaseSetMap(decode_params(json_argument("map-json", &map_json)?)?)
                        .into()
                }
                TimebaseCommand::Update(args) => Canonical::TimebaseUpdate(TimebaseUpdateParams {
                    bpm: args.bpm,
                    time_signature_numerator: args.time_signature_numerator,
                    time_signature_denominator: args.time_signature_denominator,
                })
                .into(),
            },
            MusicCommand::ExportMidi(args) => Project::MusicExportMidi(MidiExportParams {
                clip_id: args.clip_id,
                track_id: args.track_id,
                output: args.output,
            })
            .into(),
            MusicCommand::MidiClip { command } => match command {
                MusicMidiClipCommand::Create(args) => {
                    Canonical::MusicMidiClipCreate(MusicalMidiClipCreateParams {
                        track_id: args.track_id,
                        start: text("/start", args.start)?,
                        end: text("/end", args.end)?,
                        name: args.name,
                    })
                    .into()
                }
                MusicMidiClipCommand::Resize(args) => {
                    if args.start.is_none() && args.end.is_none() {
                        return Err("--start or --end is required for clip resize".into());
                    }
                    Canonical::MusicMidiClipResize(MusicalMidiClipResizeParams {
                        clip_id: args.clip_id,
                        start: optional_text("/start", args.start)?,
                        end: optional_text("/end", args.end)?,
                    })
                    .into()
                }
            },
            MusicCommand::Note { command } => match command {
                MusicNoteCommand::List(args) => Canonical::MusicNoteList(MusicalNoteListParams {
                    clip_id: args.clip_id,
                    track_id: args.track_id,
                    start: optional_text("/start", args.start)?,
                    end: optional_text("/end", args.end)?,
                    include_ids: args.include_ids,
                    raw: args.raw,
                })
                .into(),
                MusicNoteCommand::Get(args) => Canonical::MusicNoteGet(NoteIdParams {
                    clip_id: args.clip_id,
                    note_id: args.note_id,
                })
                .into(),
                MusicNoteCommand::Insert(args) => {
                    Canonical::MusicNoteInsert(MusicalNoteInsertParams {
                        clip_id: args.clip_id,
                        clip_to_end: args.clip_to_end,
                        notes: note_input(args.notes_json, args.notes_file, args.stdin)?,
                    })
                    .into()
                }
                MusicNoteCommand::Update(args) => {
                    Canonical::MusicNoteUpdate(MusicalNoteUpdateParams {
                        lyric: if args.clear_lyric {
                            Some(None)
                        } else {
                            args.lyric.map(Some)
                        },
                        clip_id: args.clip_id,
                        note_id: args.note_id,
                        pitch: optional_text("/pitch", args.pitch)?,
                        position: optional_text("/position", args.position)?,
                        duration: optional_text("/duration", args.duration)?,
                        velocity: args.velocity,
                        channel: args.channel,
                    })
                    .into()
                }
                MusicNoteCommand::Remove(args) => Canonical::MusicNoteRemove(NoteIdParams {
                    clip_id: args.clip_id,
                    note_id: args.note_id,
                })
                .into(),
                MusicNoteCommand::Transform(args) => {
                    Canonical::MusicNoteTransform(MusicalNoteTransformParams {
                        clip_id: args.clip_id,
                        track_id: args.track_id,
                        start: optional_text("/start", args.start)?,
                        end: optional_text("/end", args.end)?,
                        pitch: optional_text("/pitch", args.pitch)?,
                        channel: args.channel,
                        timing_offset: optional_text("/timingOffset", args.timing_offset)?,
                        velocity_offset: args.velocity_offset,
                        transpose_semitones: args.transpose_semitones,
                    })
                    .into()
                }
            },
            MusicCommand::Region { command } => match command {
                MusicRegionCommand::List => Canonical::MusicRegionList(empty).into(),
                MusicRegionCommand::Add(args) => Canonical::MusicRegionAdd(RegionAddParams {
                    name: args.name,
                    start: text("/start", args.start)?,
                    end: text("/end", args.end)?,
                })
                .into(),
                MusicRegionCommand::Update(args) => {
                    Canonical::MusicRegionUpdate(RegionUpdateParams {
                        region_id: args.region_id,
                        name: args.name,
                        start: optional_text("/start", args.start)?,
                        end: optional_text("/end", args.end)?,
                    })
                    .into()
                }
                MusicRegionCommand::Remove(args) => Canonical::MusicRegionRemove(RegionIdParams {
                    region_id: args.region_id,
                })
                .into(),
            },
            MusicCommand::Harmony { command } => match command {
                MusicHarmonyCommand::Resolve(args) => {
                    Canonical::MusicHarmonyResolve(HarmonyResolveParams { chord: args.chord })
                        .into()
                }
                MusicHarmonyCommand::List => Canonical::MusicHarmonyList(empty).into(),
                MusicHarmonyCommand::Insert(args) => harmony_insert(args)?,
                MusicHarmonyCommand::Update(args) => harmony_update(args)?,
                MusicHarmonyCommand::Remove(args) => {
                    let event_ids_json = quoted_input("event-ids-json", &args.event_ids_json)?;
                    let event_ids = serde_json::from_str::<Vec<String>>(&event_ids_json)
                        .map_err(|error| format!("--event-ids-json is invalid JSON: {error}"))?;
                    Canonical::MusicHarmonyRemove(HarmonyRemoveParams { event_ids }).into()
                }
                MusicHarmonyCommand::Realize(args) => harmony_realize(args)?,
            },
            MusicCommand::Phrase { command } => match command {
                MusicPhraseCommand::Insert(args) => {
                    let (pattern, placements) = phrase_input(args.phrase_json, args.phrase_file)?;
                    Canonical::MusicPhraseInsert(PhraseInsertParams {
                        clip_id: args.clip_id,
                        pattern,
                        placements,
                        channel: args.channel,
                    })
                    .into()
                }
                MusicPhraseCommand::Preview(args) => {
                    let (pattern, placements) = phrase_input(args.phrase_json, args.phrase_file)?;
                    Canonical::MusicPhrasePreview(PhrasePreviewParams {
                        clip_id: args.clip_id,
                        pattern,
                        placements,
                        channel: args.channel,
                        include_notes: args.include_notes,
                    })
                    .into()
                }
            },
        },
        CliCommand::Clip { command } => match command {
            ClipCommand::Audio { command } => match command {
                AudioClipCommand::List => Canonical::AudioClipList(empty).into(),
                AudioClipCommand::AddAsset(args) => {
                    Canonical::AudioClipAddAsset(ClipAddAssetParams {
                        asset_id: args.asset_id,
                        name: args.name,
                        start_tick: args.start_tick,
                        track_id: args.track_id,
                    })
                    .into()
                }
                AudioClipCommand::Update(args) => audio_clip_update(args)?,
                AudioClipCommand::Trim(args) => Canonical::AudioClipTrim(AudioClipTrimParams {
                    clip_id: args.clip_id,
                    start_tick: args.start_tick,
                    source_range: FrameRange {
                        start: args.source_start,
                        end: args.source_end,
                    },
                })
                .into(),
                AudioClipCommand::Split(args) => Canonical::AudioClipSplit(ClipSplitParams {
                    clip_id: args.clip_id,
                    split_tick: args.split_tick,
                })
                .into(),
                AudioClipCommand::Duplicate(args) => {
                    Canonical::AudioClipDuplicate(clip_id(args)).into()
                }
                AudioClipCommand::Merge(args) => Canonical::AudioClipMerge(ClipMergeParams {
                    first_clip_id: args.first_clip_id,
                    second_clip_id: args.second_clip_id,
                })
                .into(),
                AudioClipCommand::Crossfade(args) => {
                    Canonical::AudioClipCrossfade(AudioClipCrossfadeParams {
                        first_clip_id: args.first_clip_id,
                        second_clip_id: args.second_clip_id,
                    })
                    .into()
                }
            },
            ClipCommand::Midi { command } => match command {
                MidiClipCommand::Note { command } => match command {
                    MidiNoteCommand::Insert(args) => {
                        Canonical::MidiNoteInsert(MidiNoteInsertParams {
                            clip_id: args.clip_id,
                            notes: note_input(args.notes_json, args.notes_file, args.stdin)?,
                        })
                        .into()
                    }
                    MidiNoteCommand::UpdateMany(args) => {
                        Canonical::MidiNoteUpdateMany(MidiNoteUpdateManyParams {
                            clip_id: args.clip_id,
                            updates: field(
                                "/updates",
                                json_argument("updates-json", &args.updates_json)?,
                            )?,
                        })
                        .into()
                    }
                    MidiNoteCommand::RemoveMany(args) => {
                        Canonical::MidiNoteRemoveMany(NoteIdsParams {
                            clip_id: args.clip_id,
                            note_ids: id_list(args.note_ids, args.note_ids_json, "note-ids")?,
                        })
                        .into()
                    }
                    MidiNoteCommand::Quantize(args) => {
                        Canonical::MidiNoteQuantize(MidiNoteQuantizeParams {
                            clip_id: args.clip_id,
                            note_ids: id_list(args.note_ids, args.note_ids_json, "note-ids")?,
                            grid_ticks: args.grid_ticks,
                        })
                        .into()
                    }
                    MidiNoteCommand::Transform(args) => {
                        Canonical::MidiNoteTransform(MidiNoteTransformParams {
                            clip_id: args.clip_id,
                            note_ids: id_list(args.note_ids, args.note_ids_json, "note-ids")?,
                            transpose_semitones: args.transpose_semitones,
                            velocity_offset: args.velocity_offset,
                        })
                        .into()
                    }
                    MidiNoteCommand::Duplicate(args) => {
                        Canonical::MidiNoteDuplicate(MidiNoteDuplicateParams {
                            clip_id: args.clip_id,
                            note_ids: id_list(args.note_ids, args.note_ids_json, "note-ids")?,
                            offset_ticks: args.offset_ticks,
                        })
                        .into()
                    }
                },
                MidiClipCommand::InstrumentEvent { command } => match command {
                    InstrumentEventCommand::List { clip_id } => {
                        Canonical::InstrumentEventList(InstrumentEventClipParams { clip_id }).into()
                    }
                    InstrumentEventCommand::Add {
                        clip_id,
                        tick,
                        kind_json,
                    } => Canonical::InstrumentEventAdd(InstrumentEventAddParams {
                        clip_id,
                        tick,
                        kind: decode_params(json_argument("kind-json", &kind_json)?)?,
                    })
                    .into(),
                    InstrumentEventCommand::Set {
                        clip_id,
                        events_json,
                    } => Canonical::InstrumentEventSet(InstrumentEventSetParams {
                        clip_id,
                        events: decode_params(json_argument("events-json", &events_json)?)?,
                    })
                    .into(),
                    InstrumentEventCommand::Update {
                        clip_id,
                        event_json,
                    } => Canonical::InstrumentEventUpdate(InstrumentEventUpdateParams {
                        clip_id,
                        event: decode_params(json_argument("event-json", &event_json)?)?,
                    })
                    .into(),
                    InstrumentEventCommand::Remove { clip_id, event_id } => {
                        Canonical::InstrumentEventRemove(InstrumentEventRemoveParams {
                            clip_id,
                            event_id,
                        })
                        .into()
                    }
                },
                MidiClipCommand::Merge(args) => Canonical::MidiClipMerge(ClipMergeParams {
                    first_clip_id: args.first_clip_id,
                    second_clip_id: args.second_clip_id,
                })
                .into(),
                MidiClipCommand::List => Canonical::MidiClipList(empty).into(),
                MidiClipCommand::Create(args) => Canonical::MidiClipCreate(MidiClipCreateParams {
                    track_id: args.track_id,
                    start_tick: args.start_tick,
                    duration_ticks: args.duration_ticks,
                    name: args.name,
                })
                .into(),
                MidiClipCommand::AddAsset(args) => {
                    Canonical::MidiClipAddAsset(ClipAddAssetParams {
                        asset_id: args.asset_id,
                        name: args.name,
                        start_tick: args.start_tick,
                        track_id: args.track_id,
                    })
                    .into()
                }
                MidiClipCommand::Update(args) => midi_clip_update(args)?,
                MidiClipCommand::Trim(args) => Canonical::MidiClipTrim(MidiClipTrimParams {
                    clip_id: args.clip_id,
                    start_tick: args.start_tick,
                    duration_ticks: args.duration_ticks,
                })
                .into(),
                MidiClipCommand::Split(args) => Canonical::MidiClipSplit(ClipSplitParams {
                    clip_id: args.clip_id,
                    split_tick: args.split_tick,
                })
                .into(),
                MidiClipCommand::Duplicate(args) => {
                    Canonical::MidiClipDuplicate(clip_id(args)).into()
                }
            },
            ClipCommand::Remove(args) => Canonical::ClipRemove(ClipRemoveParams {
                audio_clip_ids: id_list(
                    args.audio_clip_ids,
                    args.audio_clip_ids_json,
                    "audio-clip-ids",
                )?,
                midi_clip_ids: id_list(
                    args.midi_clip_ids,
                    args.midi_clip_ids_json,
                    "midi-clip-ids",
                )?,
            })
            .into(),
            ClipCommand::Paste(args) => Canonical::ClipPaste(ClipPasteParams {
                audio_clip_ids: id_list(
                    args.audio_clip_ids,
                    args.audio_clip_ids_json,
                    "audio-clip-ids",
                )?,
                midi_clip_ids: id_list(
                    args.midi_clip_ids,
                    args.midi_clip_ids_json,
                    "midi-clip-ids",
                )?,
                start_tick: args.start_tick,
            })
            .into(),
        },
        CliCommand::Automation { command } => match command {
            AutomationCommand::Get(args) => Canonical::AutomationGet(AutomationGetParams {
                target: args.into_target()?,
            })
            .into(),
            AutomationCommand::Evaluate(args) => {
                Canonical::AutomationEvaluate(AutomationEvaluateParams {
                    target: args.target.into_target()?,
                    start: args
                        .start
                        .parse()
                        .map_err(|error: riffra_core::DomainError| error.to_string())?,
                    end: args
                        .end
                        .parse()
                        .map_err(|error: riffra_core::DomainError| error.to_string())?,
                    grid: args
                        .grid
                        .parse()
                        .map_err(|error: riffra_core::DomainError| error.to_string())?,
                    sample_rate: args.sample_rate,
                })
                .into()
            }
            AutomationCommand::List(args) => {
                let owner = match (args.track_id, args.bus_id, args.master) {
                    (Some(id), None, false) => Some(riffra_core::EffectOwner::Track { id }),
                    (None, Some(id), false) => Some(riffra_core::EffectOwner::Bus { id }),
                    (None, None, true) => Some(riffra_core::EffectOwner::Master),
                    (None, None, false) => None,
                    _ => return Err("select at most one automation owner".into()),
                };
                Canonical::AutomationList(AutomationListParams { owner }).into()
            }
            AutomationCommand::Set(args) => {
                let encoded = match (args.points_json, args.points_file) {
                    (Some(encoded), None) => encoded,
                    (None, Some(path)) => fs::read_to_string(&path)
                        .map_err(|error| format!("cannot read {}: {error}", path.display()))?,
                    _ => return Err("select exactly one of --points-json or --points-file".into()),
                };
                Canonical::AutomationSet(AutomationSetParams {
                    target: args.target.into_target()?,
                    interpolation: text("/interpolation", args.interpolation)?,
                    points: field("/points", json_argument("points", &encoded)?)?,
                })
                .into()
            }
            AutomationCommand::Clear(args) => Canonical::AutomationClear(AutomationClearParams {
                target: args.into_target()?,
            })
            .into(),
        },
        CliCommand::Asset { command } => match command {
            AssetCommand::Search(args) => {
                Runtime::LibrarySearch(LibrarySearchParams { query: args.query }).into()
            }
            AssetCommand::Update(args) => Runtime::LibraryAssetUpdate(LibraryTagParams {
                id: args.id,
                tag: args.tag,
                note: args.note,
            })
            .into(),
            AssetCommand::Related(args) => Runtime::LibraryRelated(IdParams { id: args.id }).into(),
            AssetCommand::ImportMidi(args) => Canonical::AssetImportMidi(AssetImportParams {
                path: args.path,
                name: args.name,
            })
            .into(),
            AssetCommand::Preview(args) => Runtime::AssetPreview(AssetPreviewParams {
                asset_id: args.asset_id,
                start_ms: args.start_ms,
                end_ms: args.end_ms,
                looped: args.looped.unwrap_or(false),
                gain: args.gain,
            })
            .into(),
            AssetCommand::StopPreview => Runtime::AssetPreviewStop(empty).into(),
        },
        CliCommand::Score { command } => match command {
            ScoreCommand::Validate(args) => ControlCommand::decode(
                "score.validate",
                serde_json::to_value(ScoreDocumentParams {
                    path: args.path,
                    bindings: args.bindings.into_iter().collect(),
                })
                .map_err(|error| RequestError::Usage(error.to_string()))?,
            ),
            ScoreCommand::Inspect(args) => ControlCommand::decode(
                "score.inspect",
                serde_json::to_value(ScoreInspectParams {
                    path: args.path,
                    bindings: args.bindings.into_iter().collect(),
                    events: args.events,
                })
                .map_err(|error| RequestError::Usage(error.to_string()))?,
            ),
            ScoreCommand::Spec(args) => ControlCommand::decode(
                "score.spec",
                serde_json::to_value(ScoreSpecParams {
                    topics: args.topic.into_iter().map(Into::into).collect(),
                })
                .map_err(|error| RequestError::Usage(error.to_string()))?,
            ),
        }
        .map_err(RequestError::from)?,
        CliCommand::Project { command } => match command {
            ProjectCommand::List => Project::ProjectList(empty).into(),
            ProjectCommand::Create(args) => {
                Project::ProjectCreate(ProjectCreateParams { name: args.name }).into()
            }
            ProjectCommand::Open(args) => Project::ProjectOpen(ProjectOpenParams {
                project_id: args.project_id,
            })
            .into(),
            ProjectCommand::Delete(args) => Project::ProjectDelete(ProjectDeleteParams {
                project_id: args.project_id,
            })
            .into(),
            ProjectCommand::Rename(args) => {
                Project::ProjectRename(ProjectRenameParams { name: args.name }).into()
            }
            ProjectCommand::Export(args) => Project::ProjectExport(ProjectExportParams {
                output: args.output,
            })
            .into(),
            ProjectCommand::ExportScore(args) => {
                Project::ProjectExportScore(ProjectExportScoreParams {
                    path: args.path,
                    link: args.link,
                })
                .into()
            }
            ProjectCommand::ExportVisual(args) => {
                Project::ProjectExportVisual(ProjectExportVisualParams { path: args.path }).into()
            }
            ProjectCommand::ExportEvents(args) => {
                Project::ProjectExportEvents(ProjectExportEventsParams {
                    path: args.path,
                    track_id: args.track_id,
                    range: render_range(
                        args.range,
                        args.start,
                        args.end,
                        args.section,
                        args.occurrence,
                        "/range",
                    )?,
                    sample_rate: args.sample_rate,
                })
                .into()
            }
            ProjectCommand::ImportScore(args) => {
                let mut bindings = std::collections::BTreeMap::new();
                for (id, path) in args.bindings {
                    if bindings.insert(id, path).is_some() {
                        return Err(RequestError::Usage("duplicate score binding".into()));
                    }
                }
                Project::ProjectImportScore(ProjectImportScoreParams {
                    path: args.path,
                    bindings,
                })
                .into()
            }
            ProjectCommand::Import(args) => {
                Project::ProjectImport(ProjectImportParams { path: args.path }).into()
            }
            ProjectCommand::RebuildScore(args) => {
                Project::ProjectRebuildScore(ProjectRebuildScoreParams {
                    path: args.path,
                    bindings: args.bindings.into_iter().collect(),
                })
                .into()
            }
            ProjectCommand::RestoreScore => Project::ProjectRestoreScore(empty).into(),
            ProjectCommand::Score { command } => match command {
                ProjectScoreCommand::WritePluginState(args) => {
                    Project::ProjectScoreWritePluginState(ScoreWritePluginStateParams {
                        owner: args.owner.into_owner()?.into(),
                        device_id: args.device_id,
                        path: args.path,
                    })
                    .into()
                }
                ProjectScoreCommand::WriteAudio(args) => {
                    Project::ProjectScoreWriteAudio(ScoreWriteAudioParams {
                        clip_id: args.clip_id,
                        path: args.path,
                    })
                    .into()
                }
            },
        },
        CliCommand::Instrument { command } => match command {
            InstrumentCommand::Definition { .. } => {
                unreachable!("Sonalloy instrument commands are handled directly by the CLI")
            }
            InstrumentCommand::Vst3 {
                command: InstrumentVst3Command::Set(args),
            } => Canonical::InstrumentVst3Set(plugin_path(args)).into(),
            InstrumentCommand::List => Canonical::InstrumentList(empty).into(),
            InstrumentCommand::Save(args) => Canonical::InstrumentSave(InstrumentSaveParams {
                definition_path: args.definition_path,
                instrument_id: args.instrument_id,
            })
            .into(),
            InstrumentCommand::Export(args) => {
                Canonical::InstrumentExport(InstrumentExportParams {
                    instrument_id: args.instrument_id,
                    output: args.output,
                })
                .into()
            }
            InstrumentCommand::CreateTrack(args) => {
                let source = match (args.source.instrument_id, args.source.plugin_path) {
                    (Some(instrument_id), None) => InstrumentTrackSource::Library { instrument_id },
                    (None, Some(plugin_path)) => InstrumentTrackSource::Vst3 { plugin_path },
                    _ => unreachable!("clap requires exactly one instrument source"),
                };
                Canonical::InstrumentTrackCreate(InstrumentTrackCreateParams {
                    name: args.name,
                    source,
                })
                .into()
            }
            InstrumentCommand::Apply(args) => Canonical::InstrumentApply(InstrumentApplyParams {
                track_id: args.track_id,
                instrument_id: args.instrument_id,
            })
            .into(),
            InstrumentCommand::Midi { command } => match command {
                InstrumentMidiCommand::Get { track_id } => {
                    Canonical::InstrumentMidiGet(TrackIdParams { track_id }).into()
                }
                InstrumentMidiCommand::Set {
                    track_id,
                    settings_json,
                } => Canonical::InstrumentMidiSet(InstrumentMidiSetParams {
                    track_id,
                    settings: decode_params(json_argument("settings-json", &settings_json)?)?,
                })
                .into(),
            },
            InstrumentCommand::Clear(args) => Canonical::InstrumentClear(track_id(args)).into(),
        },
        CliCommand::Effect { command } => match command {
            EffectCommand::Add(args) => {
                let native = args
                    .native_type
                    .as_deref()
                    .map(|kind| {
                        Ok::<_, RequestError>(NativeEffectAddSpec {
                            effect_type: riffra_core::InternalEffectType::from_kind_and_mode(
                                kind,
                                args.native_mode.as_deref(),
                            )
                            .map_err(|error| RequestError::Usage(error.to_string()))?,
                            name: args.native_name,
                            params: None,
                        })
                    })
                    .transpose()?;
                Canonical::EffectAdd(EffectAddParams {
                    owner: args.owner.into_owner()?,
                    plugin_path: args.plugin_path,
                    plugin_id: args.plugin_id,
                    native,
                })
                .into()
            }
            EffectCommand::Remove(args) => Canonical::EffectRemove(DeviceParams {
                owner: args.owner.into_owner()?,
                device_id: args.device_id,
            })
            .into(),
            EffectCommand::Reorder(args) => Canonical::EffectReorder(EffectReorderParams {
                owner: args.owner.into_owner()?,
                device_ids: id_list(args.device_ids, args.device_ids_json, "device-ids")?,
            })
            .into(),
            EffectCommand::Native { command } => match command {
                NativeEffectCommand::Set(args) => {
                    let effect_type = args
                        .native_type
                        .as_deref()
                        .map(|kind| {
                            riffra_core::InternalEffectType::from_kind_and_mode(
                                kind,
                                args.native_mode.as_deref(),
                            )
                            .map_err(|error| RequestError::Usage(error.to_string()))
                        })
                        .transpose()?;
                    let params: std::collections::BTreeMap<
                        String,
                        riffra_core::InternalParamValue,
                    > = serde_json::from_str(&args.params_json).map_err(|error| {
                        RequestError::Usage(format!("invalid --params-json: {error}"))
                    })?;
                    Canonical::InternalEffectSet(InternalEffectSetParams {
                        owner: args.owner.into_owner()?,
                        device_id: args.device_id,
                        effect_type,
                        params,
                    })
                    .into()
                }
            },
        },
        CliCommand::Device { command } => match command {
            DeviceCommand::Bypass(args) => Canonical::DeviceBypass(DeviceBypassParams {
                owner: args.owner.into_owner()?,
                device_id: args.device_id,
                bypassed: args.bypassed.unwrap_or(false),
            })
            .into(),
            DeviceCommand::Inspect(args) => Runtime::DeviceInspect(DeviceParams {
                owner: args.owner.into_owner()?,
                device_id: args.device_id,
            })
            .into(),
            DeviceCommand::Parameter { command } => match command {
                DeviceParameterCommand::List(args) => Runtime::DeviceParameterList(DeviceParams {
                    owner: args.owner.into_owner()?,
                    device_id: args.device_id,
                })
                .into(),
                DeviceParameterCommand::Get(args) => {
                    Runtime::DeviceParameterGet(DeviceParameterGetParams {
                        owner: args.owner.into_owner()?,
                        device_id: args.device_id,
                        parameter_index: args.parameter_index,
                    })
                    .into()
                }
                DeviceParameterCommand::Set(args) => {
                    Canonical::DeviceParameterSet(DeviceParameterSetParams {
                        owner: args.owner.into_owner()?,
                        device_id: args.device_id,
                        parameter_index: args.parameter_index,
                        value: args.value,
                        display: args.display,
                        nearest: args.nearest,
                    })
                    .into()
                }
            },
        },
        CliCommand::Transport { command } => match command {
            TransportCommand::Loop { command } => match command {
                RangeCommand::Set(args) => Canonical::LoopRangeSet(range(args)?).into(),
            },
            TransportCommand::Play => Runtime::TransportPlay(empty).into(),
            TransportCommand::Pause => Runtime::TransportPause(empty).into(),
            TransportCommand::Stop => Runtime::TransportStop(empty).into(),
            TransportCommand::GoToStart => Runtime::TransportGoToStart(empty).into(),
            TransportCommand::Seek(args) => {
                Runtime::TransportSeek(SeekParams { tick: args.tick }).into()
            }
        },
        CliCommand::Audition { command } => match command {
            AuditionCommand::Start(_) => {
                return Err(
                    "audition start is prepared from the timebase of the running Host".into(),
                );
            }
            AuditionCommand::Stop => Runtime::AuditionStop(empty).into(),
            AuditionCommand::Render(args) => Runtime::AuditionRender(AuditionRenderParams {
                revision: args.revision,
            })
            .into(),
        },
        CliCommand::Midi { command } => match command {
            LiveMidiCommand::Send(args) => Runtime::MidiSend(MidiSendParams {
                track_id: args.track_id,
                bytes: args.bytes,
            })
            .into(),
            LiveMidiCommand::Panic(args) => Runtime::MidiPanic(track_id(args)).into(),
        },
        CliCommand::Audio { command } => match command {
            AudioCommand::Projection { command } => match command {
                RuntimeProjectionCommand::Get => Runtime::RuntimeProjectionGet(empty).into(),
                RuntimeProjectionCommand::Retry => Runtime::RuntimeProjectionRetry(empty).into(),
            },
            AudioCommand::Status => Runtime::AudioStatus(empty).into(),
            AudioCommand::Probe => Runtime::AudioProbe(AudioProbeParams::default()).into(),
            AudioCommand::ProbeChannels(args) => {
                Runtime::AudioChannelsProbe(AudioChannelsProbeParams {
                    driver: args.driver,
                    input_device: args.input_device,
                    output_device: args.output_device,
                })
                .into()
            }
            AudioCommand::Diagnostics(args) => {
                Runtime::AudioDiagnostics(AudioDiagnosticsParams { debug: args.debug }).into()
            }
            AudioCommand::Driver { command } => match command {
                AudioDriverCommand::Get => Runtime::AudioDriverGet(empty).into(),
                AudioDriverCommand::Set(args) => Runtime::AudioDriverSet(AudioDriverConfig {
                    driver: args.driver,
                    input_device: args.input_device,
                    input_channel: args.input_channel,
                    output_device: args.output_device,
                    sample_rate: args.sample_rate,
                    buffer_size: args.buffer_size,
                })
                .into(),
            },
            AudioCommand::Recover => Runtime::AudioRecover(empty).into(),
            AudioCommand::ResetOutputOverload => Runtime::OutputOverloadReset(empty).into(),
            AudioCommand::StartupRetry => Runtime::AudioStartupRetry(empty).into(),
        },
        CliCommand::Record { command } => match command {
            RecordCommand::Punch { command } => match command {
                RangeCommand::Set(args) => Canonical::PunchRangeSet(range(args)?).into(),
            },
            RecordCommand::Start(args) => Runtime::RecordStart(RecordStartParams {
                recording_session_id: args.recording_session_id,
            })
            .into(),
            RecordCommand::Stop => Runtime::RecordStop(empty).into(),
            RecordCommand::Status => Runtime::RecordStatus(empty).into(),
            RecordCommand::List(args) => {
                Runtime::RecordList(RecordListParams { query: args.query }).into()
            }
            RecordCommand::Rename(args) => Runtime::RecordRename(RecordRenameParams {
                id: args.id,
                new_name: args.new_name,
            })
            .into(),
            RecordCommand::Archive(args) => Runtime::RecordArchive(IdParams { id: args.id }).into(),
            RecordCommand::Promote(args) => Runtime::RecordPromote(IdParams { id: args.id }).into(),
            RecordCommand::Tag(args) => Runtime::RecordTag(LibraryTagParams {
                id: args.id,
                tag: args.tag,
                note: args.note,
            })
            .into(),
            RecordCommand::Delete(args) => Runtime::RecordDelete(IdParams { id: args.id }).into(),
            RecordCommand::Duplicates => Runtime::RecordDuplicates(empty).into(),
        },
        CliCommand::Analysis { command } => match command {
            AnalysisCommand::Levels(args) => {
                let source = args.source.as_deref().map(level_source).transpose()?;
                Runtime::AnalysisLevels(AnalysisLevelsParams {
                    render_id: args.render_id,
                    grid: text("/grid", args.grid)?,
                    start: args.start.map(|value| text("/start", value)).transpose()?,
                    end: args.end.map(|value| text("/end", value)).transpose()?,
                    source,
                })
                .into()
            }
            AnalysisCommand::Measure(args) => {
                let encoded = fs::read_to_string(&args.file).map_err(|error| {
                    format!("analysis measurement file could not be read: {error}")
                })?;
                Runtime::AnalysisMeasure(decode_params(serde_json::from_str(&encoded).map_err(
                    |error| format!("analysis measurement file is invalid JSON: {error}"),
                )?)?)
                .into()
            }
            AnalysisCommand::Inspect(args) => Runtime::AnalysisInspect(AnalysisParams {
                asset_id: args.asset_id,
                path: args.path,
            })
            .into(),
        },
        CliCommand::Plugin { command } => match command {
            PluginCommand::Catalog { command } => match command {
                PluginCatalogCommand::List => Runtime::PluginCatalogList(empty).into(),
                PluginCatalogCommand::Realtime(args) => {
                    Runtime::PluginCatalogRealtime(PluginRealtimeParams {
                        plugin_id: args.plugin_id,
                        warm_up_seconds: args.warm_up_seconds,
                    })
                    .into()
                }
                PluginCatalogCommand::OwnScore(args) => {
                    Runtime::PluginCatalogOwnScore(PluginOwnScoreParams {
                        plugin_id: args.plugin_id,
                        plays_own_score: !args.off,
                    })
                    .into()
                }
            },
            PluginCommand::Scan(args) => {
                let params = PluginScanParams { path: args.path };
                if args.background {
                    Runtime::PluginScanStart(params).into()
                } else {
                    Runtime::PluginScan(params).into()
                }
            }
            PluginCommand::Preset { command } => match command {
                PluginPresetCommand::List(args) => {
                    Runtime::PluginPresetList(plugin_device(args)?).into()
                }
                PluginPresetCommand::Get(args) => {
                    Runtime::PluginPresetGet(plugin_device(args)?).into()
                }
                PluginPresetCommand::Set(args) => {
                    if args.preset.is_some() == args.preset_index.is_some() {
                        return Err(
                            "--preset and --preset-index are mutually exclusive and one is required"
                                .into(),
                        );
                    }
                    Runtime::PluginPresetSet(PluginPresetSetParams {
                        owner: args.owner.into_owner()?,
                        device_id: args.device_id,
                        preset: args.preset,
                        preset_index: args.preset_index,
                    })
                    .into()
                }
            },
            PluginCommand::State { command } => match command {
                PluginStateCommand::Save(args) => Runtime::PluginStateGet(DeviceParams {
                    owner: args.owner.into_owner()?,
                    device_id: args.device_id,
                })
                .into(),
                PluginStateCommand::Load(args) => plugin_state_load(args)?,
                PluginStateCommand::Import(args) => {
                    Canonical::PluginStateImport(PluginStateImportParams {
                        owner: args.owner.into_owner()?,
                        device_id: args.device_id,
                        state: serde_json::from_value(client::read_json_file(&args.file)?)
                            .map_err(|error| {
                                format!(
                                    "plugin state file {} is invalid: {error}",
                                    args.file.display()
                                )
                            })?,
                    })
                    .into()
                }
                PluginStateCommand::Inspect(args) => Runtime::PluginStateInspect(DeviceParams {
                    owner: args.owner.into_owner()?,
                    device_id: args.device_id,
                })
                .into(),
                PluginStateCommand::Read(args) => Runtime::PluginStateRead(PluginStateReadParams {
                    owner: args.owner.into_owner()?,
                    device_id: args.device_id,
                    path: args.path,
                    xml_path: args.xml_path,
                })
                .into(),
                PluginStateCommand::Patch(args) => plugin_state_patch(args)?,
            },
        },
        CliCommand::Missing { command } => match command {
            MissingCommand::List => Runtime::MissingList(empty).into(),
            MissingCommand::Relink(args) => Canonical::MissingRelink(MissingRelinkParams {
                asset_id: args.asset_id,
                new_path: args.new_path,
            })
            .into(),
            MissingCommand::DisablePlugin(args) => {
                Canonical::MissingDisablePlugin(DeviceIdParams {
                    device_id: args.device_id,
                })
                .into()
            }
            MissingCommand::ReplacePlugin(args) => {
                Canonical::MissingReplacePlugin(MissingPluginReplaceParams {
                    device_id: args.device_id,
                    new_path: args.new_path,
                })
                .into()
            }
        },
        CliCommand::Render { command } => match command {
            RenderCommand::Start(args) => render_start(args)?,
            RenderCommand::Stems(args) => render_stems(args)?,
            RenderCommand::Remix(args) => render_remix(args)?,
            RenderCommand::Capture(args) => {
                let targets = args
                    .track_id
                    .into_iter()
                    .map(|id| CaptureTarget::Track { id })
                    .chain(
                        args.track_source
                            .into_iter()
                            .map(|id| CaptureTarget::TrackSource { id }),
                    )
                    .chain(args.bus_id.into_iter().map(|id| CaptureTarget::Bus { id }))
                    .chain(args.master.then_some(CaptureTarget::Master))
                    .chain(
                        args.effect_input
                            .into_iter()
                            .map(|device_id| CaptureTarget::EffectInput { device_id }),
                    )
                    .chain(
                        args.effect_output
                            .into_iter()
                            .map(|device_id| CaptureTarget::EffectOutput { device_id }),
                    )
                    .collect();
                Runtime::RenderCapture(RenderCaptureParams {
                    targets,
                    all_tracks: args.all_tracks,
                    all_buses: args.all_buses,
                    gain_reduction: args.gain_reduction,
                    all_gain_reductions: args.all_gain_reductions,
                    range: render_range(
                        args.range,
                        args.start,
                        args.end,
                        args.section,
                        args.occurrence,
                        "/range",
                    )?,
                    output_directory: args
                        .output_directory
                        .map(|path| path.to_string_lossy().into_owned()),
                })
                .into()
            }
            RenderCommand::Export(args) => Runtime::RenderExport(RenderExportParams {
                render_id: args.render_id,
                output_path: args.output_path.to_string_lossy().into_owned(),
            })
            .into(),
            RenderCommand::Settings { command } => match command {
                MixdownCommand::Get => Canonical::MixdownGet(empty).into(),
                MixdownCommand::Set { settings_json } => Canonical::MixdownSet(decode_params(
                    json_argument("settings-json", &settings_json)?,
                )?)
                .into(),
            },
            RenderCommand::List => Runtime::RenderList(EmptyParams {}).into(),
            RenderCommand::Delete(args) => Runtime::RenderDelete(RenderDeleteParams {
                render_id: args.render_id,
            })
            .into(),
        },
        CliCommand::Job { command } => match command {
            JobCommand::Get(args) => Runtime::JobGet(IdParams { id: args.into_id() }).into(),
            JobCommand::Cancel(args) => Runtime::JobCancel(IdParams { id: args.id }).into(),
            JobCommand::Wait(_) => {
                return Err("job wait is handled locally by an attached one-shot CLI".into());
            }
        },
    })
}

/// Decodes one CLI-supplied value into a params field, reporting an invalid
/// value at `pointer` as the Host reports invalid params.
fn field<T: DeserializeOwned>(pointer: &str, value: Value) -> Result<T, CommandDecodeError> {
    decode_params(value).map_err(|error| match error {
        CommandDecodeError::InvalidParams {
            message,
            mut details,
        } => {
            if let Some(Value::String(path)) = details.get_mut("path") {
                *path = format!("{pointer}{path}");
            }
            CommandDecodeError::InvalidParams { message, details }
        }
        error => error,
    })
}

fn text<T: DeserializeOwned>(pointer: &str, value: String) -> Result<T, CommandDecodeError> {
    field(pointer, Value::String(value))
}

fn optional_text<T: DeserializeOwned>(
    pointer: &str,
    value: Option<String>,
) -> Result<Option<T>, CommandDecodeError> {
    value.map(|value| text(pointer, value)).transpose()
}

/// Reads `@path` references as file contents; other input is taken verbatim.
fn quoted_input(flag: &str, encoded: &str) -> Result<String, String> {
    if let Some(path) = encoded.strip_prefix('@') {
        std::fs::read_to_string(path)
            .map_err(|error| format!("--{flag} file could not be read: {error}"))
    } else {
        Ok(encoded.to_owned())
    }
}

fn json_argument(flag: &str, encoded: &str) -> Result<Value, String> {
    serde_json::from_str(&quoted_input(flag, encoded)?)
        .map_err(|error| format!("--{flag} is invalid JSON: {error}"))
}

fn track_id(args: IdArg) -> TrackIdParams {
    TrackIdParams {
        track_id: args.track_id,
    }
}

fn clip_id(args: ClipIdArg) -> ClipIdParams {
    ClipIdParams {
        clip_id: args.clip_id,
    }
}

fn plugin_path(args: PluginPathArgs) -> PluginPathParams {
    PluginPathParams {
        track_id: args.track_id,
        plugin_path: args.plugin_path,
        plugin_id: args.plugin_id,
    }
}

fn plugin_device(args: PluginDeviceArgs) -> Result<DeviceParams, String> {
    Ok(DeviceParams {
        owner: args.owner.into_owner()?,
        device_id: args.device_id,
    })
}

fn range(args: RangeArgs) -> Result<RangeParams, CommandDecodeError> {
    Ok(RangeParams {
        enabled: args.enabled.unwrap_or(false),
        start: text("/start", args.start)?,
        end: text("/end", args.end)?,
    })
}

fn render_start(args: RenderStartArgs) -> Result<ControlCommand, RequestError> {
    let range = render_range(
        args.range,
        args.start,
        args.end,
        args.section,
        args.occurrence,
        "/options/range",
    )?;
    Ok(Runtime::RenderStart(RenderStartParams {
        options: Some(RenderOptions {
            range,
            normalize: args.normalize.unwrap_or(false),
            track_id: args.track_id,
            render_mode: args.render_mode.as_deref().map(render_mode).transpose()?,
            output_path: args
                .output_path
                .map(|path| path.to_string_lossy().into_owned()),
        }),
    })
    .into())
}

fn render_mode(mode: &str) -> Result<RenderMode, RequestError> {
    match mode {
        "offline" => Ok(RenderMode::Offline),
        "realtime" => Ok(RenderMode::Realtime),
        other => Err(format!("unknown render mode: {other}").into()),
    }
}

fn render_stems(args: RenderStemsArgs) -> Result<ControlCommand, RequestError> {
    if args.all_tracks == !args.track_id.is_empty() {
        return Err("exactly one of --all-tracks or --track-id is required".into());
    }
    Ok(Runtime::RenderStems(RenderStemsParams {
        all_tracks: args.all_tracks,
        track_ids: args.track_id,
        range: render_range(
            args.range,
            args.start,
            args.end,
            args.section,
            args.occurrence,
            "/range",
        )?,
        output_directory: args
            .output_directory
            .map(|path| path.to_string_lossy().into_owned()),
    })
    .into())
}

fn render_remix(args: RenderRemixArgs) -> Result<ControlCommand, RequestError> {
    let mut tracks: Vec<RemixTrackChange> = Vec::new();
    let mut change = |flag: &str, entry: &str| -> Result<(), RequestError> {
        let (track_id, value) = entry
            .rsplit_once('=')
            .ok_or_else(|| format!("{flag} expects TRACK_ID=VALUE, got {entry}"))?;
        let track_id: TrackId = track_id
            .parse()
            .map_err(|error: riffra_core::DomainError| {
                format!("{flag} track id is invalid: {error}")
            })?;
        let value = value
            .parse::<f64>()
            .map_err(|_| format!("{flag} value is not a number: {entry}"))?;
        let index = match tracks.iter().position(|change| change.track_id == track_id) {
            Some(index) => index,
            None => {
                tracks.push(RemixTrackChange {
                    track_id,
                    gain_db: 0.0,
                    pan: None,
                });
                tracks.len() - 1
            }
        };
        if flag == "--track" {
            tracks[index].gain_db = value;
        } else {
            tracks[index].pan = Some(value);
        }
        Ok(())
    };
    for entry in &args.tracks {
        change("--track", entry)?;
    }
    for entry in &args.pans {
        change("--pan", entry)?;
    }
    Ok(Runtime::RenderRemix(RenderRemixParams {
        render_id: args.render_id,
        tracks,
        output_path: args
            .output_path
            .map(|path| path.to_string_lossy().into_owned()),
    })
    .into())
}

fn level_source(source: &str) -> Result<LevelSource, String> {
    fn typed<T: std::str::FromStr<Err = riffra_core::DomainError>>(id: &str) -> Result<T, String> {
        id.parse().map_err(|error: T::Err| error.to_string())
    }
    match source.split_once(':') {
        None if source == "master" => Ok(LevelSource::Master),
        None if source == "mixdown" => Ok(LevelSource::Mixdown {
            rendered_track_id: None,
        }),
        Some(("track", id)) if !id.is_empty() => Ok(LevelSource::Track { id: typed(id)? }),
        Some(("track-source", id)) if !id.is_empty() => {
            Ok(LevelSource::TrackSource { id: typed(id)? })
        }
        Some(("bus", id)) if !id.is_empty() => Ok(LevelSource::Bus { id: id.into() }),
        Some(("effect-input", id)) if !id.is_empty() => Ok(LevelSource::EffectInput {
            device_id: typed(id)?,
        }),
        Some(("effect-output", id)) if !id.is_empty() => Ok(LevelSource::EffectOutput {
            device_id: typed(id)?,
        }),
        _ => Err("source must be master, mixdown, track:<id>, track-source:<id>, bus:<id>, effect-input:<id>, or effect-output:<id>".into()),
    }
}

fn render_range(
    range: String,
    start: Option<String>,
    end: Option<String>,
    section: Option<String>,
    occurrence: Option<u32>,
    pointer: &str,
) -> Result<RenderRange, RequestError> {
    let has_start = start.is_some();
    let has_end = end.is_some();
    if has_start != has_end {
        return Err("--start and --end must be provided together".into());
    }
    if section.is_some() != occurrence.is_some() {
        return Err("--section and --occurrence must be provided together".into());
    }
    if let (Some(section), Some(occurrence)) = (section, occurrence) {
        if range == "loop-range" {
            return Err("--range loop-range cannot be combined with --section".into());
        }
        if has_start || has_end {
            return Err("--section cannot be combined with --start or --end".into());
        }
        if section.is_empty() {
            return Err("--section must not be empty".into());
        }
        if occurrence == 0 {
            return Err("--occurrence must be positive".into());
        }
        return Ok(RenderRange::Section {
            name: section,
            occurrence,
        });
    }
    Ok(match (range.as_str(), start, end) {
        ("entire-arrangement", None, None) => RenderRange::EntireArrangement,
        ("loop-range", None, None) => RenderRange::LoopRange,
        ("entire-arrangement", Some(start), Some(end)) => RenderRange::TimeSelection {
            start: text(&format!("{pointer}/start"), start)?,
            end: text(&format!("{pointer}/end"), end)?,
        },
        ("loop-range", _, _) => {
            return Err("--range loop-range cannot be combined with --start or --end".into());
        }
        (other, _, _) => {
            return Err(
                format!("--range must be entire-arrangement or loop-range (got {other})").into(),
            );
        }
    })
}

fn note_input<T: DeserializeOwned>(
    notes_json: Option<String>,
    notes_file: Option<PathBuf>,
    use_stdin: bool,
) -> Result<Vec<T>, RequestError> {
    let notes = json_source(notes_json, notes_file, use_stdin, "notes", true)?
        .expect("required JSON source is present");
    if !notes.is_array() {
        return Err("note input must be a JSON array".into());
    }
    Ok(field("/notes", notes)?)
}

fn harmony_insert(args: MusicalHarmonyInsertArgs) -> Result<ControlCommand, RequestError> {
    let events = json_source(args.events_json, args.events_file, false, "events", true)?
        .expect("required JSON source is present");
    if !events.is_array() {
        return Err("events input must be a JSON array".into());
    }
    Ok(Canonical::MusicHarmonyInsert(HarmonyInsertParams {
        events: field("/events", events)?,
    })
    .into())
}

fn json_source(
    inline: Option<String>,
    file: Option<PathBuf>,
    use_stdin: bool,
    field: &str,
    required: bool,
) -> Result<Option<Value>, String> {
    let source_names = if use_stdin {
        format!("--{field}-json, --{field}-file, or --stdin")
    } else {
        format!("--{field}-json or --{field}-file")
    };
    let source_count =
        usize::from(inline.is_some()) + usize::from(file.is_some()) + usize::from(use_stdin);
    if source_count > 1 {
        return Err(format!("only one of {source_names} may be specified"));
    }
    if required && source_count == 0 {
        return Err(format!("one of {source_names} is required"));
    }
    if source_count == 0 {
        return Ok(None);
    }
    let encoded = if let Some(inline) = inline {
        quoted_input(&format!("{field}-json"), &inline)?
    } else if let Some(file) = file {
        std::fs::read_to_string(&file)
            .map_err(|error| format!("--{field}-file could not be read: {error}"))?
    } else {
        let mut encoded = String::new();
        std::io::stdin()
            .read_to_string(&mut encoded)
            .map_err(|error| format!("--stdin could not be read: {error}"))?;
        encoded
    };
    serde_json::from_str::<Value>(&encoded)
        .map(Some)
        .map_err(|error| format!("{field} input is invalid JSON: {error}"))
}

fn plugin_state_load(args: PluginStateLoadArgs) -> Result<ControlCommand, RequestError> {
    let encoded = std::fs::read_to_string(&args.file)
        .map_err(|error| format!("--file could not be read: {error}"))?;
    let state = serde_json::from_str::<Value>(&encoded)
        .map_err(|error| format!("--file is invalid JSON: {error}"))?;
    Ok(Runtime::PluginStateSet(PluginStateSetParams {
        owner: args.owner.into_owner()?,
        device_id: args.device_id,
        state: field("/state", state)?,
    })
    .into())
}

fn plugin_state_patch(args: PluginStatePatchArgs) -> Result<ControlCommand, RequestError> {
    let operations = match &args.operations_file {
        Some(file) => {
            let encoded = std::fs::read_to_string(file)
                .map_err(|error| format!("--operations-file could not be read: {error}"))?;
            serde_json::from_str(&encoded)
                .map_err(|error| format!("--operations-file is invalid: {error}"))?
        }
        None => plugin_state_patch_flags(&args)?,
    };
    if operations.is_empty() {
        return Err("plugin state patch requires at least one edit"
            .to_owned()
            .into());
    }
    Ok(Runtime::PluginStatePatch(PluginStatePatchParams {
        owner: args.owner.into_owner()?,
        device_id: args.device_id,
        operations,
    })
    .into())
}

fn plugin_state_patch_flags(
    args: &PluginStatePatchArgs,
) -> Result<Vec<PluginStatePatchOperation>, RequestError> {
    let assignment = |flag: &str, text: &str| -> Result<(String, String), RequestError> {
        text.split_once('=')
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .ok_or_else(|| format!("{flag} must be NAME=VALUE: {text}").into())
    };
    let mut operations = Vec::new();
    for text in &args.set {
        let (path, value) = assignment("--set", text)?;
        operations.push(PluginStatePatchOperation::Set {
            path,
            value: PluginStateValue::Text(value),
        });
    }
    for text in &args.set_file {
        let (path, file) = assignment("--set-file", text)?;
        let value = std::fs::read_to_string(&file)
            .map_err(|error| format!("--set-file {file} could not be read: {error}"))?;
        operations.push(PluginStatePatchOperation::Set {
            path,
            value: PluginStateValue::Text(value),
        });
    }
    if !args.xml_set.is_empty() {
        let values = args
            .xml_set
            .iter()
            .map(|text| {
                let (xml_path, value) = assignment("--xml-set", text)?;
                Ok(PluginStateXmlValue { xml_path, value })
            })
            .collect::<Result<Vec<_>, RequestError>>()?;
        operations.push(PluginStatePatchOperation::SetXml {
            path: args.path.clone().unwrap_or_default(),
            values,
        });
    }
    Ok(operations)
}

fn harmony_update(args: MusicalHarmonyUpdateArgs) -> Result<ControlCommand, RequestError> {
    let patch = json_argument("patch-json", &args.patch_json)?;
    let Value::Object(mut params) = patch else {
        return Err("--patch-json must contain a JSON object".into());
    };
    if params.contains_key("eventId") {
        return Err("--patch-json must not contain eventId".into());
    }
    params.insert("eventId".into(), Value::String(args.event_id));
    Ok(
        Canonical::MusicHarmonyUpdate(decode_params::<HarmonyUpdateParams>(Value::Object(params))?)
            .into(),
    )
}

fn harmony_realize(args: MusicalHarmonyRealizeArgs) -> Result<ControlCommand, RequestError> {
    let rhythm = json_source(args.rhythm_json, args.rhythm_file, false, "rhythm", false)?
        .map(|rhythm| field("/rhythm", rhythm))
        .transpose()?;
    Ok(Canonical::MusicHarmonyRealize(HarmonyRealizeParams {
        clip_id: args.clip_id,
        start: optional_text("/start", args.start)?,
        end: optional_text("/end", args.end)?,
        lowest_octave: args.lowest_octave,
        rhythm,
        velocity: args.velocity,
        channel: args.channel,
    })
    .into())
}

fn session_apply(args: SessionApplyArgs) -> Result<ControlCommand, RequestError> {
    let contents = fs::read_to_string(&args.file)
        .map_err(|error| format!("session apply file could not be read: {error}"))?;
    let mut operations = Vec::new();
    for (line_index, line) in contents.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut operation = serde_json::from_str::<BatchOperation>(line).map_err(|error| {
            format!(
                "session apply line {} is not a valid Control Command: {error}",
                line_index + 1
            )
        })?;
        client::resolve_field_files(&operation.command, &mut operation.params)
            .map_err(|error| format!("session apply line {}: {error}", line_index + 1))?;
        operations.push(operation);
    }
    if operations.is_empty() {
        return Err("session apply file must contain at least one command".into());
    }
    Ok(Canonical::SessionApply(SessionApplyParams {
        operations,
        include_created_ids: args.include_created_ids,
        replace: args.replace,
    })
    .into())
}

/// Reads a phrase object holding exactly `pattern` and `placements`.
fn phrase_input(
    phrase_json: Option<String>,
    phrase_file: Option<PathBuf>,
) -> Result<(PhrasePattern, Vec<PhrasePlacement>), RequestError> {
    let phrase = json_source(phrase_json, phrase_file, false, "phrase", true)?
        .expect("required JSON source is present");
    let Value::Object(mut phrase) = phrase else {
        return Err("phrase input must contain a JSON object".into());
    };
    if phrase.contains_key("clipId") {
        return Err("--phrase-json must not contain clipId".into());
    }
    let pattern = phrase
        .remove("pattern")
        .ok_or_else(|| "--phrase-json must contain pattern".to_string())?;
    let placements = phrase
        .remove("placements")
        .ok_or_else(|| "--phrase-json must contain placements".to_string())?;
    if !phrase.is_empty() {
        return Err("--phrase-json may contain only pattern and placements".into());
    }
    Ok((
        field("/pattern", pattern)?,
        field("/placements", placements)?,
    ))
}

fn id_list<T: DeserializeOwned>(
    ids: Vec<T>,
    encoded: Option<String>,
    flag: &str,
) -> Result<Vec<T>, String> {
    let Some(encoded) = encoded else {
        return Ok(ids);
    };
    if !ids.is_empty() {
        return Err(format!("--{flag} and --{flag}-json cannot be combined"));
    }
    let encoded = quoted_input(&format!("{flag}-json"), &encoded)?;
    serde_json::from_str::<Vec<T>>(&encoded)
        .map_err(|error| format!("--{flag}-json is invalid JSON: {error}"))
}

fn audio_clip_update(args: AudioClipUpdateArgs) -> Result<ControlCommand, RequestError> {
    let patch = match args.patch {
        Some(patch) => field("/patch", json_argument("patch", &patch)?)?,
        None => AudioClipPatch {
            name: args.name,
            track_id: args.track_id,
            start_tick: args.start_tick.map(TimelineTick),
            gain_db: args.gain_db,
            pan: args.pan,
            loop_enabled: args.loop_enabled,
            muted: args.muted,
            ..AudioClipPatch::default()
        },
    };
    Ok(Canonical::AudioClipUpdate(AudioClipUpdateParams {
        clip_id: args.clip_id,
        patch,
    })
    .into())
}

fn midi_clip_update(args: MidiClipUpdateArgs) -> Result<ControlCommand, RequestError> {
    let patch = match args.patch {
        Some(patch) => field("/patch", json_argument("patch", &patch)?)?,
        None => MidiClipPatch {
            name: args.name,
            track_id: args.track_id,
            start_tick: args.start_tick.map(TimelineTick),
            duration_ticks: args.duration_ticks,
            muted: args.muted,
            loop_enabled: args.loop_enabled,
            ..MidiClipPatch::default()
        },
    };
    Ok(Canonical::MidiClipUpdate(MidiClipUpdateParams {
        clip_id: args.clip_id,
        patch,
    })
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};
    use serde_json::json;

    /// The wire form of a built command, as a Host receives it.
    struct Wire {
        name: String,
        params: Value,
    }

    #[test]
    fn export_visual_takes_the_folder_as_a_positional_path() {
        // Arrange
        let folder = std::env::temp_dir().join("my-song-visual");

        // Act
        let export = wire(
            Cli::try_parse_from([
                "riffra",
                "project",
                "export-visual",
                folder.to_str().unwrap(),
            ])
            .unwrap(),
        );
        let with_audio = Cli::try_parse_from([
            "riffra",
            "--attach",
            "project",
            "export-visual",
            folder.to_str().unwrap(),
            "--with-audio",
        ])
        .unwrap();

        // Assert
        assert_eq!(export.name, "project.export-visual");
        assert_eq!(export.params, json!({"path": folder}));
        assert!(matches!(
            with_audio.command,
            Some(CliCommand::Project {
                command: ProjectCommand::ExportVisual(ProjectExportVisualArgs {
                    with_audio: true,
                    ..
                })
            })
        ));
    }

    #[test]
    fn automation_commands_resolve_targets_and_reject_mismatched_parameters() {
        // Arrange / Act
        let pan = wire(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "get",
                "--track-id",
                "track:1",
                "--parameter",
                "pan",
            ])
            .unwrap(),
        );
        let master = wire(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "set",
                "--master",
                "--parameter",
                "gain",
                "--interpolation",
                "step",
                "--points-json",
                "[]",
            ])
            .unwrap(),
        );
        let device = wire(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "clear",
                "--device-id",
                "fx",
                "--parameter-id",
                "stable",
            ])
            .unwrap(),
        );
        let list = wire(Cli::try_parse_from(["riffra", "automation", "list"]).unwrap());
        let evaluation = wire(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "evaluate",
                "--bus-id",
                "bus:1",
                "--parameter",
                "gain",
                "--start",
                "20:1",
                "--end",
                "22:1",
                "--grid",
                "1/32",
                "--sample-rate",
                "48000",
            ])
            .unwrap(),
        );
        let sidechain = wire(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "set",
                "--sidechain-send-id",
                "sidechain:1",
                "--parameter",
                "level",
                "--interpolation",
                "linear",
                "--points-json",
                "[]",
            ])
            .unwrap(),
        );

        // Assert
        assert_eq!(
            pan.params["target"],
            json!({"kind":"trackMix","trackId":"track:1","parameter":"pan"})
        );
        assert_eq!(master.params["target"], json!({"kind":"masterGain"}));
        assert_eq!(master.params["interpolation"], "step");
        assert_eq!(
            device.params["target"],
            json!({"kind":"deviceParameter","deviceId":"fx","parameterId":"stable"})
        );
        assert_eq!(
            sidechain.params["target"],
            json!({"kind":"sidechainSendLevel","sidechainSendId":"sidechain:1"})
        );
        assert_eq!(list.name, "automation.list");
        assert_eq!(evaluation.name, "automation.evaluate");
        assert_eq!(
            evaluation.params,
            json!({"target":{"kind":"busMix","busId":"bus:1","parameter":"gain"},"start":"20:1","end":"22:1","grid":"1/32","sampleRate":48000})
        );
        assert!(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "get",
                "--master",
                "--bus-id",
                "bus",
                "--parameter",
                "gain"
            ])
            .is_err()
        );
        let invalid = AutomationTargetArgs {
            track_id: None,
            bus_id: None,
            master: true,
            send_id: None,
            sidechain_send_id: None,
            device_id: None,
            parameter_id: None,
            parameter: Some("pan".into()),
        };
        assert!(invalid.into_target().is_err());
    }

    #[test]
    fn mixer_commands_preserve_routing_controls() {
        let bus = wire(
            Cli::try_parse_from([
                "riffra", "mixer", "bus", "add", "--name", "Reverb", "--kind", "return",
            ])
            .unwrap(),
        );
        let send = wire(
            Cli::try_parse_from([
                "riffra",
                "mixer",
                "send",
                "add",
                "--track-id",
                "track:1",
                "--return-bus-id",
                "bus:1",
                "--level-db",
                "-12",
                "--pre-fader",
            ])
            .unwrap(),
        );
        let master = wire(
            Cli::try_parse_from(["riffra", "mixer", "output", "set", "--track-id", "track:1"])
                .unwrap(),
        );
        let sidechain = wire(
            Cli::try_parse_from([
                "riffra",
                "mixer",
                "sidechain",
                "add",
                "--source-track-id",
                "track:1",
                "--target-device-id",
                "device:1",
                "--level-db",
                "-6",
                "--pre-fader",
            ])
            .unwrap(),
        );
        let sidechain_update = wire(
            Cli::try_parse_from([
                "riffra",
                "mixer",
                "sidechain",
                "update",
                "--sidechain-send-id",
                "sidechain-send:1",
                "--patch-json",
                r#"{"enabled": false}"#,
            ])
            .unwrap(),
        );
        let sidechain_remove = wire(
            Cli::try_parse_from([
                "riffra",
                "mixer",
                "sidechain",
                "remove",
                "--sidechain-send-id",
                "sidechain-send:1",
            ])
            .unwrap(),
        );
        let sidechain_list =
            wire(Cli::try_parse_from(["riffra", "mixer", "sidechain", "list"]).unwrap());

        assert_eq!(bus.name, "mixer.bus.add");
        assert_eq!(bus.params, json!({ "name": "Reverb", "kind": "return" }));
        assert_eq!(send.name, "mixer.send.add");
        assert_eq!(
            send.params,
            json!({
                "trackId": "track:1", "returnBusId": "bus:1", "levelDb": -12.0, "position": "preFader",
            })
        );
        assert_eq!(master.name, "mixer.output.set");
        assert_eq!(
            master.params,
            json!({ "trackId": "track:1", "busId": null })
        );
        assert_eq!(sidechain.name, "mixer.sidechain.add");
        assert_eq!(
            sidechain.params,
            json!({
                "sourceTrackId": "track:1", "targetDeviceId": "device:1", "levelDb": -6.0,
                "position": "preFader",
            })
        );
        assert_eq!(sidechain_update.name, "mixer.sidechain.update");
        assert_eq!(
            sidechain_update.params["sidechainSendId"],
            "sidechain-send:1"
        );
        assert_eq!(sidechain_update.params["patch"]["enabled"], false);
        assert_eq!(sidechain_remove.name, "mixer.sidechain.remove");
        assert_eq!(
            sidechain_remove.params,
            json!({ "sidechainSendId": "sidechain-send:1" })
        );
        assert_eq!(sidechain_list.name, "mixer.sidechain.list");
    }

    #[test]
    fn effect_commands_resolve_native_effect_kinds_from_the_catalog() {
        // Act
        let add = wire(
            Cli::try_parse_from([
                "riffra",
                "effect",
                "add",
                "--track-id",
                "track:1",
                "--native-type",
                "delay",
            ])
            .unwrap(),
        );
        let set = wire(
            Cli::try_parse_from([
                "riffra",
                "effect",
                "native",
                "set",
                "--master",
                "--device-id",
                "device:1",
                "--native-type",
                "delay",
                "--params-json",
                r#"{"mix":50}"#,
            ])
            .unwrap(),
        );
        let default_mode_add = wire(
            Cli::try_parse_from([
                "riffra",
                "effect",
                "add",
                "--track-id",
                "track:1",
                "--native-type",
                "saturator",
            ])
            .unwrap(),
        );
        let ambient_set = wire(
            Cli::try_parse_from([
                "riffra",
                "effect",
                "native",
                "set",
                "--master",
                "--device-id",
                "device:1",
                "--native-type",
                "reverb",
                "--native-mode",
                "ambient",
                "--params-json",
                r#"{"size":90,"mix":35}"#,
            ])
            .unwrap(),
        );
        let unsupported_mode = Cli::try_parse_from([
            "riffra",
            "effect",
            "add",
            "--track-id",
            "track:1",
            "--native-type",
            "delay",
            "--native-mode",
            "clean",
        ])
        .unwrap()
        .request();

        // Assert
        assert_eq!(
            add.params["native"],
            json!({"effectType": {"kind": "delay"}, "name": null, "params": null})
        );
        assert_eq!(set.params["effectType"], json!({"kind": "delay"}));
        assert_eq!(set.params["params"], json!({"mix": 50.0}));
        assert_eq!(
            default_mode_add.params["native"],
            json!({"effectType": {"kind": "saturator", "mode": "tape"}, "name": null, "params": null}),
            "an omitted mode resolves to the saturator default"
        );
        assert_eq!(
            ambient_set.params["effectType"],
            json!({"kind": "reverb", "mode": "ambient"})
        );
        assert_eq!(
            ambient_set.params["params"],
            json!({"size": 90.0, "mix": 35.0})
        );
        assert!(matches!(unsupported_mode, Err(RequestError::Usage(_))));
    }

    #[test]
    fn render_stems_maps_track_ids_and_shared_time_range() {
        let command = wire(
            Cli::try_parse_from([
                "riffra",
                "render",
                "stems",
                "--track-id",
                "track:1,track:2",
                "--start",
                "9:1",
                "--end",
                "13:1",
            ])
            .unwrap(),
        );

        assert_eq!(command.name, "render.stems");
        assert_eq!(command.params["allTracks"], false);
        assert_eq!(command.params["trackIds"], json!(["track:1", "track:2"]));
        assert_eq!(command.params["range"]["kind"], "timeSelection");
        assert_eq!(command.params["range"]["start"], "9:1");
        assert_eq!(command.params["range"]["end"], "13:1");

        let missing_selection = Cli::try_parse_from(["riffra", "render", "stems"])
            .unwrap()
            .request();
        let conflicting_selection = Cli::try_parse_from([
            "riffra",
            "render",
            "stems",
            "--all-tracks",
            "--track-ids",
            "track:1",
        ])
        .unwrap()
        .request();
        assert!(missing_selection.is_err());
        assert!(conflicting_selection.is_err());

        let capture = wire(
            Cli::try_parse_from([
                "riffra",
                "render",
                "capture",
                "--track-ids",
                "track:1",
                "--track-ids",
                "track:2",
                "--track-source",
                "track:1",
                "--bus-id",
                "bus:1",
                "--master",
                "--effect-input",
                "device:1",
                "--effect-output",
                "device:1",
                "--gain-reduction",
                "device:1",
                "--section",
                "chorus",
                "--occurrence",
                "2",
            ])
            .unwrap(),
        );
        assert_eq!(capture.name, "render.capture");
        assert_eq!(
            capture.params["targets"],
            json!([
                {"kind":"track","id":"track:1"}, {"kind":"track","id":"track:2"},
                {"kind":"trackSource","id":"track:1"},
                {"kind":"bus","id":"bus:1"}, {"kind":"master"},
                {"kind":"effectInput","deviceId":"device:1"},
                {"kind":"effectOutput","deviceId":"device:1"}
            ])
        );
        assert_eq!(capture.params["gainReduction"], json!(["device:1"]));
        assert_eq!(
            capture.params["range"],
            json!({"kind":"section","name":"chorus","occurrence":2})
        );
        let capture_all = wire(
            Cli::try_parse_from([
                "riffra",
                "render",
                "capture",
                "--all-tracks",
                "--all-buses",
                "--all-gain-reductions",
            ])
            .unwrap(),
        );
        assert_eq!(capture_all.params["targets"], json!([]));
        for flag in ["allTracks", "allBuses", "allGainReductions"] {
            assert_eq!(capture_all.params[flag], json!(true), "{flag}");
        }
        let levels = wire(
            Cli::try_parse_from([
                "riffra",
                "analysis",
                "levels",
                "--render-id",
                "render-example",
                "--grid",
                "1/16",
                "--source",
                "effect-output:device:1",
                "--start",
                "9:1",
                "--end",
                "13:1",
                "--wait",
            ])
            .unwrap(),
        );
        assert_eq!(levels.name, "analysis.levels");
        assert_eq!(
            levels.params["source"],
            json!({"kind":"effectOutput","deviceId":"device:1"})
        );
        assert_eq!(levels.params["grid"], "1/16");
    }

    #[test]
    fn render_start_forces_the_render_mode_for_one_job() {
        // Arrange
        let arguments = ["riffra", "render", "start", "--render-mode", "realtime"];

        // Act
        let render = wire(Cli::try_parse_from(arguments).unwrap());

        // Assert
        assert_eq!(render.name, "render.start");
        assert_eq!(render.params["options"]["renderMode"], "realtime");
        assert!(
            Cli::try_parse_from(["riffra", "render", "start", "--render-mode", "fast"]).is_err()
        );
    }

    #[test]
    fn render_remix_collects_gain_and_pan_per_track() {
        // Arrange
        let arguments = [
            "riffra",
            "render",
            "remix",
            "--render-id",
            "render-1-a",
            "--track",
            "bass=-2.5,lead=1",
            "--pan",
            "lead=-0.3",
        ];

        // Act
        let remix = wire(Cli::try_parse_from(arguments).unwrap());

        // Assert
        assert_eq!(remix.name, "render.remix");
        assert_eq!(remix.params["renderId"], "render-1-a");
        assert_eq!(
            remix.params["tracks"],
            json!([
                {"trackId": "bass", "gainDb": -2.5, "pan": null},
                {"trackId": "lead", "gainDb": 1.0, "pan": -0.3},
            ])
        );
        let unchanged = ["riffra", "render", "remix", "--render-id", "render-1-a"];
        let unchanged = wire(Cli::try_parse_from(unchanged).unwrap());
        assert_eq!(unchanged.params["tracks"], json!([]));
    }

    #[test]
    fn render_output_paths_are_absolute_and_export_is_a_runtime_command() {
        let render = wire(
            Cli::try_parse_from(["riffra", "render", "start", "--output", "exports/mix.wav"])
                .unwrap(),
        );
        assert_eq!(render.name, "render.start");
        assert!(
            render.params["options"]["outputPath"]
                .as_str()
                .unwrap()
                .starts_with(
                    &std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .to_string()
                )
        );

        let export = wire(
            Cli::try_parse_from([
                "riffra",
                "render",
                "export",
                "--render-id",
                "render-123-abcd",
                "--output",
                "exports/copy.wav",
            ])
            .unwrap(),
        );
        assert_eq!(export.name, "render.export");
        assert_eq!(export.params["renderId"], "render-123-abcd");
        assert!(std::path::Path::new(export.params["outputPath"].as_str().unwrap()).is_absolute());

        assert_eq!(
            wire(Cli::try_parse_from(["riffra", "render", "list"]).unwrap()).name,
            "render.list"
        );
        let clean = wire(
            Cli::try_parse_from([
                "riffra",
                "render",
                "delete",
                "--render-id",
                "render-123-abcd",
            ])
            .unwrap(),
        );
        assert_eq!(clean.name, "render.delete");
        assert_eq!(clean.params["renderId"], "render-123-abcd");
    }

    #[test]
    fn invalid_musical_values_report_their_params_path() {
        // Arrange
        let cli = Cli::try_parse_from([
            "riffra",
            "music",
            "midi-clip",
            "create",
            "--track-id",
            "track:1",
            "--start",
            "0:1",
            "--end",
            "5:1",
        ])
        .unwrap();

        // Act
        let RequestError::Params(error) = cli.request().unwrap_err() else {
            panic!("an invalid position is a params error");
        };

        // Assert
        let details = error.details();
        assert_eq!(details["path"], "/start");
        assert_eq!(details["value"], "0:1");
    }

    fn wire(cli: Cli) -> Wire {
        let command = cli.request().unwrap();
        let name = command.name().to_owned();
        let mut encoded = serde_json::to_value(command).unwrap();
        Wire {
            name,
            params: encoded["params"].take(),
        }
    }

    #[test]
    fn history_diff_takes_a_number_or_a_named_revision() {
        // Arrange
        let named = [
            "riffra",
            "history",
            "diff",
            "--from",
            "previous",
            "--to",
            "score-base",
        ];
        let numbered = ["riffra", "history", "diff", "--from", "3", "--to", "head"];

        // Act
        let named = wire(Cli::try_parse_from(named).unwrap());
        let numbered = wire(Cli::try_parse_from(numbered).unwrap());
        let unknown = Cli::try_parse_from([
            "riffra", "history", "diff", "--from", "four", "--to", "head",
        ]);

        // Assert
        assert_eq!(named.name, "history.diff");
        assert_eq!(named.params, json!({"from": "previous", "to": "scoreBase"}));
        assert_eq!(numbered.params, json!({"from": 3, "to": "head"}));
        assert!(unknown.is_err());
    }

    #[test]
    fn audition_start_takes_a_revision_and_a_musical_range() {
        // Arrange
        let started = Cli::try_parse_from([
            "riffra",
            "audition",
            "start",
            "--revision",
            "3",
            "--start",
            "5:1",
            "--end",
            "9:1",
        ])
        .unwrap();
        let stopped = wire(Cli::try_parse_from(["riffra", "audition", "stop"]).unwrap());
        let rendered =
            wire(Cli::try_parse_from(["riffra", "audition", "render", "--revision", "4"]).unwrap());
        let invalid = Cli::try_parse_from([
            "riffra",
            "audition",
            "start",
            "--revision",
            "3",
            "--start",
            "five",
            "--end",
            "9:1",
        ]);

        // Act
        let Some(CliCommand::Audition {
            command: AuditionCommand::Start(args),
        }) = started.command
        else {
            panic!("audition start must parse into its command");
        };

        // Assert
        assert_eq!(serde_json::to_value(&args.revision).unwrap(), json!(3));
        assert_eq!(args.start, "5:1".parse().unwrap());
        assert_eq!(args.end, "9:1".parse().unwrap());
        assert_eq!(stopped.name, "audition.stop");
        assert_eq!(stopped.params, json!({}));
        assert_eq!(rendered.name, "audition.render");
        assert_eq!(rendered.params, json!({"revision": 4}));
        assert!(invalid.is_err());
    }

    #[test]
    fn every_command_and_option_has_help() {
        fn assert_help(command: &clap::Command, path: &str) {
            let about = command
                .get_about()
                .map(|about| about.to_string())
                .unwrap_or_default();
            assert!(
                !about.trim().is_empty(),
                "command `{path}` is missing about"
            );
            for arg in command.get_arguments() {
                if arg.get_id() == "help" || arg.get_id() == "version" {
                    continue;
                }
                if arg.get_id() == "args" && arg.is_positional() {
                    continue;
                }
                let help = arg
                    .get_help()
                    .map(|help| help.to_string())
                    .unwrap_or_default();
                assert!(
                    !help.trim().is_empty(),
                    "option `{path}` `{}` is missing help",
                    arg.get_id()
                );
            }
            for sub in command.get_subcommands() {
                let sub_path = format!("{path} {}", sub.get_name());
                assert_help(sub, &sub_path);
            }
        }

        let command = Cli::command();
        command.clone().debug_assert();
        assert_help(&command, "riffra");
    }

    #[test]
    fn plugin_scan_selects_result_or_background_job() {
        let synchronous =
            wire(Cli::try_parse_from(["riffra", "plugin", "scan", "--path", "plugins"]).unwrap());
        let background = wire(
            Cli::try_parse_from([
                "riffra",
                "plugin",
                "scan",
                "--path",
                "plugins",
                "--background",
            ])
            .unwrap(),
        );
        assert_eq!(synchronous.name, "plugin.scan");
        assert_eq!(background.name, "plugin.scan.start");
        assert_eq!(synchronous.params, background.params);
    }

    #[test]
    fn clip_update_patch_conflicts_with_field_flags() {
        let audio = Cli::try_parse_from([
            "riffra",
            "clip",
            "audio",
            "update",
            "--clip-id",
            "clip:1",
            "--patch",
            "{}",
            "--name",
            "renamed",
        ]);
        assert!(audio.is_err(), "--patch must reject individual field flags");

        let midi = Cli::try_parse_from([
            "riffra",
            "clip",
            "midi",
            "update",
            "--clip-id",
            "clip:1",
            "--patch",
            "{}",
            "--name",
            "renamed",
        ]);
        assert!(midi.is_err(), "--patch must reject individual field flags");

        let fields_only = Cli::try_parse_from([
            "riffra",
            "clip",
            "audio",
            "update",
            "--clip-id",
            "clip:1",
            "--name",
            "renamed",
        ])
        .expect("field flags alone must parse");
        assert!(fields_only.request().is_ok());
    }

    #[test]
    fn float_options_reject_non_finite_values() {
        for arguments in [
            vec![
                "riffra",
                "session",
                "settings",
                "update",
                "--master-db",
                "NaN",
            ],
            vec![
                "riffra",
                "track",
                "update",
                "--track-id",
                "track:1",
                "--gain-db",
                "inf",
            ],
            vec![
                "riffra",
                "clip",
                "audio",
                "update",
                "--clip-id",
                "clip:1",
                "--pan",
                "NaN",
            ],
            vec!["riffra", "music", "timebase", "update", "--bpm", "NaN"],
        ] {
            assert!(
                Cli::try_parse_from(arguments).is_err(),
                "non-finite float values must be rejected"
            );
        }

        let finite = Cli::try_parse_from([
            "riffra",
            "track",
            "update",
            "--track-id",
            "track:1",
            "--gain-db",
            "-3.5",
        ])
        .expect("finite float values must parse");
        assert!(finite.request().is_ok());
    }

    #[test]
    fn instrument_commands_use_common_ids_and_keep_vst3_distinct() {
        let cli =
            Cli::try_parse_from(["riffra", "--data-root", "data", "instrument", "list"]).unwrap();
        assert_eq!(wire(cli).name, "instrument.list");

        for (flag, value, expected_source) in [
            (
                "--instrument-id",
                "builtin:01-clean-sub-bass",
                json!({"kind":"library", "instrumentId":"builtin:01-clean-sub-bass"}),
            ),
            (
                "--plugin-path",
                "Keys.vst3",
                json!({"kind":"vst3", "pluginPath":std::env::current_dir().unwrap().join("Keys.vst3")}),
            ),
        ] {
            let request = wire(
                Cli::try_parse_from([
                    "riffra",
                    "instrument",
                    "create-track",
                    "--name",
                    "Keys",
                    flag,
                    value,
                ])
                .unwrap(),
            );
            assert_eq!(request.name, "instrument.track.create");
            assert_eq!(
                request.params,
                json!({"name":"Keys", "source":expected_source})
            );
        }
        assert!(
            Cli::try_parse_from(["riffra", "instrument", "create-track", "--name", "Keys"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "riffra",
                "instrument",
                "create-track",
                "--name",
                "Keys",
                "--instrument-id",
                "builtin:a",
                "--plugin-path",
                "Keys.vst3"
            ])
            .is_err()
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "instrument",
            "apply",
            "--track-id",
            "track:keys",
            "--instrument-id",
            "builtin:01-clean-sub-bass",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "instrument.apply");
        assert_eq!(
            request.params,
            json!({"trackId":"track:keys","instrumentId":"builtin:01-clean-sub-bass"})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "instrument",
            "save",
            "definition.json",
            "--instrument-id",
            "user:018f5d40-1b9e-7b9d-a70b-7a5b4f4e4c3e",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "instrument.save");
        assert_eq!(
            request.params["definitionPath"],
            json!(std::env::current_dir().unwrap().join("definition.json"))
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "instrument",
            "vst3",
            "set",
            "--track-id",
            "track:keys",
            "--plugin-path",
            "C:\\Plugins\\Keys.vst3",
        ])
        .unwrap();
        assert_eq!(wire(cli).name, "instrument.vst3.set");
    }

    #[test]
    fn preserves_cli_local_options_without_leaking_into_protocol_params() {
        let cli = Cli::try_parse_from([
            "riffra",
            "plugin",
            "state",
            "save",
            "--track-id",
            "track:keys",
            "--device-id",
            "device:synth",
            "--output",
            "state.json",
        ])
        .unwrap();

        assert_eq!(
            cli.plugin_state_save_output(),
            Some(PathBuf::from("state.json"))
        );
        let request = wire(cli);
        assert_eq!(request.name, "plugin.state.get");
        assert_eq!(
            request.params,
            json!({"owner":{"kind":"track","id":"track:keys"},"deviceId":"device:synth"})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "plugin",
            "state",
            "read",
            "--track-id",
            "track:keys",
            "--device-id",
            "device:synth",
            "--path",
            "Plugin",
            "--output",
            "multi.xml",
        ])
        .unwrap();
        assert_eq!(
            cli.plugin_state_read_output(),
            Some(PathBuf::from("multi.xml"))
        );
        let request = wire(cli);
        assert_eq!(request.name, "plugin.state.read");
        assert_eq!(request.params["path"], "Plugin");
        assert!(request.params.get("output").is_none());

        let cli = Cli::try_parse_from([
            "riffra",
            "plugin",
            "state",
            "patch",
            "--track-id",
            "track:keys",
            "--device-id",
            "device:synth",
            "--set",
            "Gain=0.5",
            "--path",
            "Plugin",
            "--xml-set",
            "Part0/InstrumentPath=a=b",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "plugin.state.patch");
        assert_eq!(
            request.params["operations"],
            json!([
                {"op":"set","path":"Gain","value":"0.5"},
                {"op":"setXml","path":"Plugin","values":[{"xmlPath":"Part0/InstrumentPath","value":"a=b"}]}
            ])
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "timebase",
            "update",
            "--bpm",
            "140",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.timebase.update");
        assert_eq!(
            request.params,
            json!({"bpm": 140.0, "timeSignatureNumerator": null, "timeSignatureDenominator": null})
        );

        let cli =
            Cli::try_parse_from(["riffra", "audio", "diagnostics", "--json", "--debug"]).unwrap();

        assert_eq!(cli.audio_diagnostics_options(), Some((true, true)));
        let request = wire(cli);
        assert_eq!(request.name, "audio.diagnostics");
        assert_eq!(request.params, json!({"debug": true}));
    }

    #[test]
    fn music_commands_preserve_musical_input_without_calculating_ticks() {
        let clear = Cli::try_parse_from([
            "riffra",
            "music",
            "note",
            "update",
            "--clip-id",
            "c",
            "--note-id",
            "n",
            "--clear-lyric",
        ])
        .unwrap();
        assert_eq!(wire(clear).params["lyric"], serde_json::Value::Null);
        assert!(
            Cli::try_parse_from([
                "riffra",
                "music",
                "note",
                "update",
                "--clip-id",
                "c",
                "--note-id",
                "n",
                "--clear-lyric",
                "--lyric",
                "き"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from(["riffra", "music", "export-midi", "--output", "voice.mid"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "riffra",
                "music",
                "export-midi",
                "--output",
                "voice.mid",
                "--clip-id",
                "c",
                "--track-id",
                "t"
            ])
            .is_err()
        );
        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "midi-clip",
            "create",
            "--track-id",
            "track:1",
            "--start",
            "5:1",
            "--end",
            "13:1",
            "--name",
            "Piano",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.midi-clip.create");
        assert_eq!(
            request.params,
            json!({"trackId":"track:1","start":"5:1","end":"13:1","name":"Piano"})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "note",
            "insert",
            "--clip-id",
            "midi-clip:1",
            "--notes-json",
            r#"[{"pitch":"C4","position":"5:1","duration":"1/8"}]"#,
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.note.insert");
        assert_eq!(
            request.params,
            json!({
                "clipId":"midi-clip:1",
                "clipToEnd":false,
                "notes":[{"pitch":"C4","position":"5:1","duration":"1/8"}]
            })
        );
        let cli = Cli::try_parse_from([
            "riffra",
            "--attach",
            "music",
            "note",
            "insert",
            "--clip-id",
            "midi-clip:1",
            "--clip-to-end",
            "--notes-json",
            r#"[{"pitch":"C4","position":"5:1","duration":"1/8"}]"#,
        ])
        .unwrap();
        assert_eq!(wire(cli).params["clipToEnd"], true);

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "clip", "midi",
            "update",
            "--clip-id",
            "midi-clip:1",
            "--patch",
            r#"{"notes":[{"id":"note:1","note":60,"startTick":0,"durationTicks":480,"velocity":100,"channel":1}]}"#,
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "clip.midi.update");
        assert_eq!(
            request.params,
            json!({
                "clipId":"midi-clip:1",
                "patch":{"notes":[{"id":"note:1","note":60,"startTick":0,"durationTicks":480,"velocity":100,"channel":1}]}
            })
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "note",
            "transform",
            "--track-id",
            "track:drums",
            "--start",
            "5:1",
            "--end",
            "13:1",
            "--pitch",
            "D2",
            "--timing-offset",
            "-1/48",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.note.transform");
        assert_eq!(
            request.params,
            json!({
                "clipId":null,
                "trackId":"track:drums",
                "start":"5:1",
                "end":"13:1",
                "pitch":"D2",
                "channel":null,
                "timingOffset":"-1/48",
                "velocityOffset":null,
                "transposeSemitones":null
            })
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "region",
            "add",
            "--name",
            "A'",
            "--start",
            "5:1",
            "--end",
            "13:1",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.region.add");
        assert_eq!(
            request.params,
            json!({"name":"A'","start":"5:1","end":"13:1"})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "session",
            "inspect",
            "--start",
            "9:1",
            "--end",
            "13:1",
            "--track-id",
            "track:keys",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "session.inspect");
        assert_eq!(
            request.params,
            json!({"start":"9:1","end":"13:1","trackId":"track:keys"})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "render",
            "start",
            "--start",
            "9:1",
            "--end",
            "13:1",
            "--track-id",
            "track:keys",
        ])
        .unwrap();
        assert_eq!(
            wire(cli).params["options"]["range"],
            json!({"kind":"timeSelection","start":"9:1","end":"13:1"})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "render",
            "start",
            "--range",
            "loop-range",
            "--start",
            "9:1",
            "--end",
            "13:1",
        ])
        .unwrap();
        assert!(cli.request().is_err());

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "render",
            "start",
            "--start",
            "9:1",
        ])
        .unwrap();
        assert!(cli.request().is_err());

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "harmony",
            "insert",
            "--events-json",
            r#"[{"start":"1:1","end":"2:1","chord":"Dm9"}]"#,
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.harmony.insert");
        assert_eq!(
            request.params,
            json!({"events":[{"start":"1:1","end":"2:1","chord":"Dm9","pitches":null,"root":null,"bass":null,"label":null}]})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "harmony",
            "realize",
            "--clip-id",
            "midi-clip:1",
            "--lowest-octave",
            "3",
            "--rhythm-json",
            r#"{"length":"1/2","steps":[{"offset":"0/1","duration":"1/8"}]}"#,
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.harmony.realize");
        assert_eq!(request.params["clipId"], "midi-clip:1");
        assert_eq!(request.params["lowestOctave"], 3);
        assert_eq!(request.params["rhythm"]["length"], "1/2");

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "phrase",
            "insert",
            "--clip-id",
            "midi-clip:1",
            "--phrase-json",
            r#"{"pattern":{"length":"1/1","notes":[{"offset":"0/1","duration":"1/8","semitones":0}]},"placements":[{"position":"1:1","anchor":"C4","repeats":1}]}"#,
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.phrase.insert");
        assert_eq!(request.params["clipId"], "midi-clip:1");
        assert_eq!(request.params["pattern"]["length"], "1/1");
        assert_eq!(request.params["placements"][0]["anchor"], "C4");

        let cli = Cli::try_parse_from([
            "riffra",
            "music",
            "marker",
            "add",
            "--name",
            "Chorus",
            "--position",
            "17:1",
        ])
        .unwrap();
        assert_eq!(wire(cli).params, json!({"name":"Chorus","position":"17:1"}));
        assert!(
            Cli::try_parse_from([
                "riffra", "music", "marker", "add", "--name", "Chorus", "--tick", "960"
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "riffra",
                "transport",
                "loop",
                "set",
                "--start-tick",
                "960",
                "--end-tick",
                "1920",
            ])
            .is_err()
        );
    }

    #[test]
    fn bulk_note_sources_are_exclusive_and_must_be_arrays() {
        let path = std::env::temp_dir().join(format!(
            "riffra-cli-notes-source-{}.json",
            std::process::id()
        ));
        std::fs::write(
            &path,
            br#"[{"pitch":"C4","position":"1:1","duration":"1/8"}]"#,
        )
        .unwrap();

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "note",
            "insert",
            "--clip-id",
            "midi-clip:1",
            "--notes-file",
            path.to_str().unwrap(),
        ])
        .unwrap();
        assert_eq!(
            wire(cli).params["notes"],
            json!([{"pitch":"C4","position":"1:1","duration":"1/8"}])
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "note",
            "insert",
            "--clip-id",
            "midi-clip:1",
            "--notes-json",
            "[]",
            "--notes-file",
            path.to_str().unwrap(),
        ])
        .unwrap();
        assert!(cli.request().is_err());

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "note",
            "insert",
            "--clip-id",
            "midi-clip:1",
            "--notes-json",
            "{}",
        ])
        .unwrap();
        assert!(cli.request().is_err());

        let root = std::env::temp_dir().join(format!(
            "riffra-cli-structured-sources-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let events_file = root.join("events.json");
        let rhythm_file = root.join("rhythm.json");
        let phrase_file = root.join("phrase.json");
        std::fs::write(
            &events_file,
            br#"[{"start":"1:1","end":"2:1","chord":"Dm9"}]"#,
        )
        .unwrap();
        std::fs::write(
            &rhythm_file,
            br#"{"length":"1/2","steps":[{"offset":"0/1","duration":"1/8"}]}"#,
        )
        .unwrap();
        std::fs::write(
            &phrase_file,
            br#"{"pattern":{"length":"1/1","notes":[{"offset":"0/1","duration":"1/8","semitones":0}]},"placements":[{"position":"1:1","anchor":"C4","repeats":1}]}"#,
        )
        .unwrap();

        let cli = Cli::try_parse_from([
            "riffra",
            "music",
            "harmony",
            "insert",
            "--events-file",
            events_file.to_str().unwrap(),
        ])
        .unwrap();
        assert_eq!(
            wire(cli).params,
            json!({"events":[{"start":"1:1","end":"2:1","chord":"Dm9","pitches":null,"root":null,"bass":null,"label":null}]})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "music",
            "harmony",
            "realize",
            "--clip-id",
            "midi-clip:1",
            "--rhythm-file",
            rhythm_file.to_str().unwrap(),
        ])
        .unwrap();
        assert_eq!(
            wire(cli).params["rhythm"],
            json!({"length":"1/2","steps":[{"offset":"0/1","duration":"1/8","velocity":null}]})
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "music",
            "phrase",
            "insert",
            "--clip-id",
            "midi-clip:1",
            "--phrase-file",
            phrase_file.to_str().unwrap(),
        ])
        .unwrap();
        let request = wire(cli);
        assert!(request.params.get("phrase").is_none());
        assert_eq!(request.params["pattern"]["length"], "1/1");
        assert_eq!(request.params["placements"][0]["anchor"], "C4");
        assert!(
            !request
                .params
                .to_string()
                .contains(phrase_file.to_string_lossy().as_ref())
        );

        assert!(Cli::try_parse_from(["riffra", "music", "harmony", "insert", "--stdin"]).is_err());
        assert!(
            Cli::try_parse_from([
                "riffra",
                "music",
                "harmony",
                "realize",
                "--clip-id",
                "midi-clip:1",
                "--stdin",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "riffra",
                "music",
                "phrase",
                "insert",
                "--clip-id",
                "midi-clip:1",
                "--stdin",
            ])
            .is_err()
        );
        let _ = std::fs::remove_dir_all(root);

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "clip",
            "remove",
            "--midi-clip-ids-json",
            r#"["midi-clip:recording-slot:take:C:\\takes\\lead.wav:track:1"]"#,
        ])
        .unwrap();
        assert_eq!(
            wire(cli).params,
            json!({
                "audioClipIds": [],
                "midiClipIds": ["midi-clip:recording-slot:take:C:\\takes\\lead.wav:track:1"]
            })
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "clip",
            "midi",
            "note",
            "remove-many",
            "--clip-id",
            "clip:1",
            "--note-ids",
            "note:a,note:b",
        ])
        .unwrap();
        assert_eq!(
            wire(cli).params,
            json!({"clipId":"clip:1","noteIds":["note:a","note:b"]})
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn device_inputs_select_exactly_one_representation() {
        // Arrange
        let commands = [
            (
                vec![
                    "riffra",
                    "device",
                    "parameter",
                    "set",
                    "--master",
                    "--device-id",
                    "fx",
                    "--parameter-index",
                    "0",
                ],
                "--value",
                "0.5",
                "--display",
                "250.00 ms",
            ),
            (
                vec!["riffra", "effect", "add", "--master"],
                "--plugin-path",
                "Amp.vst3",
                "--plugin-id",
                "vst3-amp",
            ),
            (
                vec!["riffra", "instrument", "vst3", "set", "--track-id", "track"],
                "--plugin-path",
                "Synth.vst3",
                "--plugin-id",
                "vst3-synth",
            ),
        ];
        for (base, first, first_value, second, second_value) in commands {
            // Act / Assert
            assert!(Cli::try_parse_from(base.clone()).is_err());
            for (flag, value) in [(first, first_value), (second, second_value)] {
                let mut args = base.clone();
                args.extend([flag, value]);
                let request = wire(Cli::try_parse_from(args).unwrap());
                let field = match flag {
                    "--value" => "value",
                    "--display" => "display",
                    "--plugin-path" => "pluginPath",
                    "--plugin-id" => "pluginId",
                    _ => unreachable!(),
                };
                let expected = if flag == "--value" {
                    json!(value.parse::<f32>().unwrap())
                } else if flag == "--plugin-path" {
                    json!(std::env::current_dir().unwrap().join(value))
                } else {
                    json!(value)
                };
                assert_eq!(request.params[field], expected);
            }
            let mut both = base;
            both.extend([first, first_value, second, second_value]);
            assert!(Cli::try_parse_from(both).is_err());
        }
    }

    #[test]
    fn validates_musical_positions_and_command_boundaries() {
        let cli = Cli::try_parse_from([
            "riffra",
            "music",
            "marker",
            "add",
            "--name",
            "Chorus",
            "--position",
            "17:1",
        ])
        .unwrap();
        assert_eq!(wire(cli).params, json!({"name":"Chorus","position":"17:1"}));

        assert!(
            Cli::try_parse_from([
                "riffra", "music", "marker", "add", "--name", "Chorus", "--tick", "960",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "riffra",
                "transport",
                "loop",
                "set",
                "--start-tick",
                "960",
                "--end-tick",
                "1920",
            ])
            .is_err()
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "music",
            "harmony",
            "update",
            "--event-id",
            "harmony:A",
            "--patch-json",
            r#"{"eventId":"harmony:B","chord":"C"}"#,
        ])
        .unwrap();

        assert!(cli.request().is_err());

        assert!(
            Cli::try_parse_from([
                "riffra",
                "--data-root",
                "data",
                "music",
                "timebase",
                "update",
                "--ppq",
                "960",
            ])
            .is_err()
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "transport",
            "loop",
            "set",
            "--enabled",
            "true",
            "--start",
            "1:1",
            "--end",
            "2:1",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(
            request.params,
            json!({"enabled":true,"start":"1:1","end":"2:1"})
        );
        assert!(
            Cli::try_parse_from([
                "riffra",
                "--data-root",
                "data",
                "transport",
                "loop",
                "set",
                "--enabled",
                "--start",
                "1:1",
                "--end",
                "2:1",
            ])
            .is_err()
        );

        let cli = Cli::try_parse_from([
            "riffra",
            "--data-root",
            "data",
            "render",
            "start",
            "--normalize",
            "true",
        ])
        .unwrap();
        assert_eq!(wire(cli).params["options"]["normalize"], true);
    }

    #[test]
    fn clip_edits_use_the_remaining_single_item_routes() {
        for kind in ["audio", "midi"] {
            let request = wire(
                Cli::try_parse_from([
                    "riffra",
                    "clip",
                    kind,
                    "merge",
                    "--first-clip-id",
                    "left",
                    "--second-clip-id",
                    "right",
                ])
                .unwrap(),
            );
            assert_eq!(request.name, format!("clip.{kind}.merge"));
            assert_eq!(
                request.params,
                json!({"firstClipId":"left", "secondClipId":"right"})
            );
        }
        // Arrange / Act
        let insert = wire(
            Cli::try_parse_from([
                "riffra",
                "clip",
                "midi",
                "note",
                "insert",
                "--clip-id",
                "midi-clip:1",
                "--notes-json",
                r#"[{"lyric":"la","pitch":60,"startTick":0,"durationTicks":480,"velocity":100,"channel":1}]"#,
            ])
            .unwrap(),
        );
        let update_many = wire(
            Cli::try_parse_from([
                "riffra",
                "clip",
                "midi",
                "note",
                "update-many",
                "--clip-id",
                "midi-clip:1",
                "--updates-json",
                r#"[{"noteId":"note:1","patch":{"velocity":90}}]"#,
            ])
            .unwrap(),
        );
        let audio_update = wire(
            Cli::try_parse_from([
                "riffra",
                "clip",
                "audio",
                "update",
                "--clip-id",
                "audio-clip:1",
                "--start-tick",
                "960",
                "--track-id",
                "track:2",
            ])
            .unwrap(),
        );
        let midi_update = wire(
            Cli::try_parse_from([
                "riffra",
                "clip",
                "midi",
                "update",
                "--clip-id",
                "midi-clip:1",
                "--start-tick",
                "960",
                "--track-id",
                "track:2",
            ])
            .unwrap(),
        );
        let clear = wire(
            Cli::try_parse_from([
                "riffra",
                "clip",
                "midi",
                "update",
                "--clip-id",
                "midi-clip:1",
                "--patch",
                r#"{"notes":[]}"#,
            ])
            .unwrap(),
        );

        // Assert
        assert_eq!(insert.name, "clip.midi.note.insert");
        assert_eq!(
            insert.params,
            json!({
                "clipId":"midi-clip:1",
                "notes":[{"lyric":"la","pitch":60,"startTick":0,"durationTicks":480,"velocity":100,"channel":1}]
            })
        );
        assert_eq!(update_many.name, "clip.midi.note.update-many");
        assert_eq!(update_many.params["clipId"], "midi-clip:1");
        assert_eq!(update_many.params["updates"][0]["noteId"], "note:1");
        assert_eq!(update_many.params["updates"][0]["patch"]["velocity"], 90);
        assert_eq!(audio_update.name, "clip.audio.update");
        assert_eq!(
            audio_update.params,
            json!({"clipId":"audio-clip:1","patch":{"trackId":"track:2","startTick":960}})
        );
        assert_eq!(midi_update.name, "clip.midi.update");
        assert_eq!(
            midi_update.params,
            json!({"clipId":"midi-clip:1","patch":{"trackId":"track:2","startTick":960}})
        );
        assert_eq!(clear.name, "clip.midi.update");
        assert_eq!(
            clear.params,
            json!({"clipId":"midi-clip:1","patch":{"notes":[]}})
        );
    }

    #[test]
    fn removed_clip_commands_are_not_recognized() {
        // Arrange / Act / Assert
        for path in [
            vec![
                "clip",
                "midi",
                "note",
                "add",
                "--clip-id",
                "midi-clip:1",
                "--pitch",
                "60",
                "--start-tick",
                "0",
                "--duration-ticks",
                "480",
                "--velocity",
                "100",
                "--channel",
                "1",
            ],
            vec![
                "clip",
                "midi",
                "note",
                "update",
                "--clip-id",
                "midi-clip:1",
                "--note-id",
                "note:1",
                "--patch",
                "{}",
            ],
            vec!["clip", "midi", "note", "clear", "--clip-id", "midi-clip:1"],
            vec![
                "clip",
                "audio",
                "move",
                "--clip-id",
                "audio-clip:1",
                "--start-tick",
                "960",
                "--track-id",
                "track:2",
            ],
            vec![
                "clip",
                "midi",
                "move",
                "--clip-id",
                "midi-clip:1",
                "--start-tick",
                "960",
                "--track-id",
                "track:2",
            ],
        ] {
            let mut argv = vec!["riffra"];
            argv.extend(path);
            assert!(Cli::try_parse_from(argv).is_err());
        }
    }

    #[test]
    fn session_apply_reads_control_commands_and_options() {
        let path = std::env::temp_dir().join(format!(
            "riffra-cli-session-apply-{}.jsonl",
            std::process::id()
        ));
        std::fs::write(
            &path,
            br#"{"command":"track.add","params":{"name":"Lead","kind":"instrument"}}

{"command":"music.midi-clip.create","params":{"trackName":"Lead","name":"Verse","start":"1:1","end":"5:1"}}
{"command":"effect.add","params":{"owner":{"kind":"track","name":"Lead"},"pluginPath":"effect.vst3"},"bind":"fx"}"#,
        )
        .unwrap();
        let cli = Cli::try_parse_from([
            "riffra",
            "session",
            "apply",
            "--file",
            path.to_str().unwrap(),
            "--include-created-ids",
            "--replace",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "session.apply");
        assert_eq!(request.params["operations"].as_array().unwrap().len(), 3);
        assert_eq!(request.params["operations"][0]["command"], "track.add");
        assert_eq!(request.params["operations"][2]["bind"], "fx");
        assert_eq!(request.params["includeCreatedIds"], true);
        assert_eq!(request.params["replace"], true);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn phrase_preview_keeps_preview_options() {
        let cli = Cli::try_parse_from([
            "riffra",
            "music",
            "phrase",
            "preview",
            "--clip-id",
            "midi-clip:1",
            "--phrase-json",
            r#"{"pattern":{"length":"1/1","notes":[{"offset":"0/1","duration":"1/8","semitones":0}]},"placements":[{"position":"1:1","anchor":"C4","repeats":1}]} "#,
            "--include-notes",
        ])
        .unwrap();
        let request = wire(cli);
        assert_eq!(request.name, "music.phrase.preview");
        assert_eq!(request.params["includeNotes"], true);
        assert_eq!(request.params["clipId"], "midi-clip:1");
    }

    #[test]
    fn session_apply_rejects_request_envelope_fields_in_operations() {
        let path = std::env::temp_dir().join(format!(
            "riffra-cli-session-apply-request-id-{}.jsonl",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"{"command":"track.add","requestId":"op","params":{"name":"Lead","kind":"instrument"}}"#,
        )
        .unwrap();
        let cli = Cli::try_parse_from([
            "riffra",
            "session",
            "apply",
            "--file",
            path.to_str().unwrap(),
        ])
        .unwrap();

        let RequestError::Usage(error) = cli.request().unwrap_err() else {
            panic!("an invalid operation line is a usage error");
        };
        assert!(error.contains("unknown field"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn json_arguments_accept_file_references_and_negative_device_values() {
        let path = std::env::temp_dir().join(format!(
            "riffra-cli-json-at-reference-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, br#"[{"id":"point:1","tick":0,"value":-6}]"#).unwrap();
        let at_reference = format!("@{}", path.display());
        let from_file = wire(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "set",
                "--master",
                "--parameter",
                "gain",
                "--interpolation",
                "step",
                "--points-json",
                &at_reference,
            ])
            .unwrap(),
        );
        let inline = wire(
            Cli::try_parse_from([
                "riffra",
                "automation",
                "set",
                "--master",
                "--parameter",
                "gain",
                "--interpolation",
                "step",
                "--points-json",
                r#"[{"id":"point:1","tick":0,"value":-6}]"#,
            ])
            .unwrap(),
        );
        assert_eq!(from_file.params["points"], inline.params["points"]);

        let cli = Cli::try_parse_from([
            "riffra",
            "automation",
            "set",
            "--master",
            "--parameter",
            "gain",
            "--interpolation",
            "step",
            "--points-json",
            "@/riffra-missing-json-reference.json",
        ])
        .unwrap();
        let RequestError::Usage(error) = cli.request().unwrap_err() else {
            panic!("a missing @file reference is a usage error");
        };
        assert!(error.contains("file could not be read"));
        let _ = std::fs::remove_file(path);

        let value = wire(
            Cli::try_parse_from([
                "riffra",
                "device",
                "parameter",
                "set",
                "--track-id",
                "track:1",
                "--device-id",
                "fx:1",
                "--parameter-index",
                "1",
                "--value",
                "-0.25",
            ])
            .unwrap(),
        );
        assert_eq!(value.params["value"], -0.25);

        let display = wire(
            Cli::try_parse_from([
                "riffra",
                "device",
                "parameter",
                "set",
                "--track-id",
                "track:1",
                "--device-id",
                "fx:1",
                "--parameter-index",
                "1",
                "--display",
                "-60.00 dB",
                "--nearest",
            ])
            .unwrap(),
        );
        assert_eq!(display.params["display"], "-60.00 dB");
        assert_eq!(display.params["nearest"], true);
        assert!(
            Cli::try_parse_from([
                "riffra",
                "device",
                "parameter",
                "set",
                "--master",
                "--device-id",
                "fx",
                "--parameter-index",
                "1",
                "--value",
                "0.5",
                "--nearest"
            ])
            .is_err()
        );
    }
}
