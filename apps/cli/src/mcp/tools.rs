//! The fixed MCP tool surface and its action-to-Control-Command mapping.

use riffra_api::client;
use riffra_api::{
    CommandScope, batchable_command_names, command_params_allow_omitted, command_params_subschema,
    command_scope,
};
use rmcp::model::{JsonObject, Tool, ToolAnnotations};
use schemars::SchemaGenerator;
use serde_json::{Map, Value, json};
use std::sync::Arc;

/// One MCP action and the Control Command it forwards to.
pub(crate) struct ActionDef {
    /// MCP action name; `None` for a tool that exposes one command directly.
    pub(crate) action: Option<&'static str>,
    pub(crate) command: &'static str,
}

/// One MCP tool.
pub(crate) struct ToolDef {
    pub(crate) name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) actions: &'static [ActionDef],
    /// True only when every action leaves the Host state unchanged.
    pub(crate) read_only: bool,
    /// True when any action can remove or replace existing Project or library state.
    /// Additive-only and transient runtime tools remain false.
    pub(crate) destructive: bool,
}

impl ToolDef {
    pub(crate) fn action(&self, name: &str) -> Option<&'static ActionDef> {
        self.actions
            .iter()
            .find(|action| action.action == Some(name))
    }
}

/// Resolves the action selected by a tool call before schema validation.
pub(crate) fn resolve_action<'a>(
    tool: &'a ToolDef,
    arguments: &JsonObject,
) -> Result<&'a ActionDef, String> {
    match arguments.get("action") {
        Some(Value::String(name)) => tool.action(name).ok_or_else(|| {
            format!(
                "unknown action for {}: {name}; expected one of {}",
                tool.name,
                action_names(tool).join(", ")
            )
        }),
        Some(_) => Err(format!("action must be a string for {}", tool.name)),
        None => tool
            .actions
            .iter()
            .find(|action| action.action.is_none())
            .ok_or_else(|| format!("action is required for {}", tool.name)),
    }
}

fn action_names(tool: &ToolDef) -> Vec<&'static str> {
    tool.actions
        .iter()
        .filter_map(|action| action.action)
        .collect()
}

const fn action(action: &'static str, command: &'static str) -> ActionDef {
    ActionDef {
        action: Some(action),
        command,
    }
}

const fn direct(command: &'static str) -> ActionDef {
    ActionDef {
        action: None,
        command,
    }
}

/// Every MCP tool in stable presentation order.
pub(crate) const TOOLS: &[ToolDef] = &[
    ToolDef {
        name: "host_info",
        description: "Inspect the running Riffra Host. Use status for connection identity, info for version and capabilities, and bootstrap for the initial project snapshot.",
        actions: &[
            action("status", "host.status"),
            action("info", "host.info"),
            action("bootstrap", "host.bootstrap"),
        ],
        read_only: true,
        destructive: false,
    },
    ToolDef {
        name: "host_shutdown",
        description: "Request graceful shutdown of the running Riffra Host.",
        actions: &[direct("host.shutdown")],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "project",
        description: "List, create, open, rename, or export Riffra Projects, or import a `.riffra` package or a Score YAML file as a new Project. Open switches the Host's active Project; rebuild_score reapplies the active Project's linked Score file and its library, state, and audio dependencies to the same Project, and returns changed false when an automatic update already did; restore_score writes the active Project's Score body back to its linked file and makes the current revision its score base; write_score_plugin_state writes a device's VST3 state into the song folder of the linked Score and returns the relative path to store; write_score_audio copies an audio clip's material into the song folder and returns the relative path, Score position, seconds, gain, and fades to store; export_score writes the active Project as a Score YAML song folder and can link the Project to it; export_visual writes the active Project's visual snapshot, its production data (controls, effects, routing, automation, ducking), and the renderer that draws it into a new folder; render the master audio into the same folder with render start and outputPath; export_events writes the notes and controls one built-in instrument Track plays as an event sequence, and returns the definition path, duration, and tempo to pass to `sonalloy render events` when tuning that instrument against its real phrase.",
        actions: &[
            action("list", "project.list"),
            action("create", "project.create"),
            action("open", "project.open"),
            action("rename", "project.rename"),
            action("import", "project.import"),
            action("import_score", "project.import-score"),
            action("rebuild_score", "project.rebuild-score"),
            action("restore_score", "project.restore-score"),
            action(
                "write_score_plugin_state",
                "project.score.write-plugin-state",
            ),
            action("write_score_audio", "project.score.write-audio"),
            action("export", "project.export"),
            action("export_score", "project.export-score"),
            action("export_visual", "project.export-visual"),
            action("export_events", "project.export-events"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "project_delete",
        description: "Permanently delete a Project that is not the active Project, including its revision history. Recordings, renders, and imported Assets in the DataRoot are kept.",
        actions: &[direct("project.delete")],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "score",
        description: "Read or write Score YAML. spec returns the chapters of the Score YAML language specification listed in topics as Markdown (omit topics for a minimal template and the topic list). validate diagnoses syntax, library references, VST3 sources, state, kits, audio, mix routing, and automation; inspect returns the expanded sections, instruments, lanes, tracks, kits, effects, buses, sends, sidechains, automation, audio clips, and events. None of these actions change a Project or create persistent assets.",
        actions: &[
            action("spec", "score.spec"),
            action("validate", "score.validate"),
            action("inspect", "score.inspect"),
        ],
        read_only: true,
        destructive: false,
    },
    ToolDef {
        name: "session_read",
        description: "Read session state. Use inspect for a lightweight agent view with optional musical range and Track scope; use get only when the complete canonical session is required.",
        actions: &[
            action("get", "session.get"),
            action("inspect", "session.inspect"),
        ],
        read_only: true,
        destructive: false,
    },
    ToolDef {
        name: "session_edit",
        description: "Edit session-wide settings or apply several canonical changes atomically. Batch operations accept trackName and clipName references and bind names for later operations.",
        actions: &[
            action("apply", "session.apply"),
            action("settings_update", "session.settings.update"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "history",
        description: "List the revisions of the active Project with its head and Score base, diff two revisions, restore one revision as a new revision, undo the latest change, or redo it. Diff compares revisions on the line or the Score base and lists what changed track by track; diff from \"scoreBase\" to \"head\" returns the changes not yet in score.yaml, with their Score positions. Restoring commits the song of any revision on the line, or of the Score base, at the end of the line.",
        actions: &[
            action("list", "history.list"),
            action("diff", "history.diff"),
            action("restore", "history.restore"),
            action("undo", "history.undo"),
            action("redo", "history.redo"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "track",
        description: "List, add, update, remove, duplicate, or reorder timeline Tracks and their mix controls.",
        actions: &[
            action("list", "track.list"),
            action("add", "track.add"),
            action("update", "track.update"),
            action("remove", "track.remove"),
            action("duplicate", "track.duplicate"),
            action("reorder", "track.reorder"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "track_input",
        description: "Set or clear audio, MIDI, and external audio-input routes on a Track.",
        actions: &[
            action("audio_input_set", "track.audio-input.set"),
            action("audio_input_clear", "track.audio-input.clear"),
            action("midi_input_set", "track.midi-input.set"),
            action("midi_input_clear", "track.midi-input.clear"),
            action("external_audio_input_set", "track.external-audio-input.set"),
            action(
                "external_audio_input_clear",
                "track.external-audio-input.clear",
            ),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "clip_audio",
        description: "List and edit Audio Clips. Merge rejoins contiguous ranges of one Asset with matching mix settings, no loops or internal fades. Move accepts several Clips in one command; use update for a single Clip.",
        actions: &[
            action("list", "clip.audio.list"),
            action("add_asset", "clip.audio.add-asset"),
            action("update", "clip.audio.update"),
            action("move", "clip.audio.move"),
            action("trim", "clip.audio.trim"),
            action("split", "clip.audio.split"),
            action("duplicate", "clip.audio.duplicate"),
            action("merge", "clip.audio.merge"),
            action("crossfade", "clip.audio.crossfade"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "clip_midi",
        description: "List and edit MIDI Clips in timeline ticks. Move accepts several Clips in one command; use update for a single Clip.",
        actions: &[
            action("list", "clip.midi.list"),
            action("create", "clip.midi.create"),
            action("add_asset", "clip.midi.add-asset"),
            action("update", "clip.midi.update"),
            action("move", "clip.midi.move"),
            action("trim", "clip.midi.trim"),
            action("split", "clip.midi.split"),
            action("merge", "clip.midi.merge"),
            action("duplicate", "clip.midi.duplicate"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "clip_midi_note",
        description: "Edit MIDI Notes in Clip-relative ticks using numeric MIDI pitches. Use update_many for one Note as well as several.",
        actions: &[
            action("insert", "clip.midi.note.insert"),
            action("update_many", "clip.midi.note.update-many"),
            action("remove_many", "clip.midi.note.remove-many"),
            action("quantize", "clip.midi.note.quantize"),
            action("transform", "clip.midi.note.transform"),
            action("duplicate", "clip.midi.note.duplicate"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "clip_midi_event",
        description: "List and edit precise instrument-control events such as sustain, pitch bend, aftertouch, and parameter changes.",
        actions: &[
            action("list", "clip.midi.instrument-event.list"),
            action("add", "clip.midi.instrument-event.add"),
            action("set", "clip.midi.instrument-event.set"),
            action("update", "clip.midi.instrument-event.update"),
            action("remove", "clip.midi.instrument-event.remove"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "clip_edit",
        description: "Remove several Clips together or paste Clips at a timeline position.",
        actions: &[
            action("remove", "clip.remove"),
            action("paste", "clip.paste"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "music_note",
        description: "Work with Notes in musical coordinates: bar:beat positions, note names, and whole-note durations.",
        actions: &[
            action("list", "music.note.list"),
            action("get", "music.note.get"),
            action("insert", "music.note.insert"),
            action("update", "music.note.update"),
            action("remove", "music.note.remove"),
            action("transform", "music.note.transform"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "music_midi",
        description: "Create or resize MIDI Clips in musical coordinates, or export the selected Clip or Track as a Standard MIDI File.",
        actions: &[
            action("clip_create", "music.midi-clip.create"),
            action("clip_resize", "music.midi-clip.resize"),
            action("export_midi", "music.export-midi"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "music_timebase",
        description: "Read or replace the tempo and time-signature map.",
        actions: &[
            action("get_map", "music.timebase.get-map"),
            action("update", "music.timebase.update"),
            action("set_map", "music.timebase.set-map"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "music_structure",
        description: "Add, update, remove, and list timeline Markers and Regions.",
        actions: &[
            action("marker_add", "music.marker.add"),
            action("marker_update", "music.marker.update"),
            action("marker_remove", "music.marker.remove"),
            action("region_list", "music.region.list"),
            action("region_add", "music.region.add"),
            action("region_update", "music.region.update"),
            action("region_remove", "music.region.remove"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "music_harmony",
        description: "Resolve chord symbols or list, insert, update, remove, and realize harmony events.",
        actions: &[
            action("resolve", "music.harmony.resolve"),
            action("list", "music.harmony.list"),
            action("insert", "music.harmony.insert"),
            action("update", "music.harmony.update"),
            action("remove", "music.harmony.remove"),
            action("realize", "music.harmony.realize"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "music_phrase",
        description: "Preview or insert a rhythm or phrase pattern into a MIDI Clip.",
        actions: &[
            action("preview", "music.phrase.preview"),
            action("insert", "music.phrase.insert"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "mixer",
        description: "Inspect the mixer, route a Track output, preview channel controls, or set and preview Master gain.",
        actions: &[
            action("get", "mixer.get"),
            action("output_set", "mixer.output.set"),
            action("channel_preview", "mixer.channel.preview"),
            action("master_gain_set", "audio.master-gain.set"),
            action("master_gain_preview", "audio.master-gain.preview"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "mixer_bus",
        description: "List, add, update, or remove Group and Return mixing channels.",
        actions: &[
            action("list", "mixer.bus.list"),
            action("add", "mixer.bus.add"),
            action("update", "mixer.bus.update"),
            action("remove", "mixer.bus.remove"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "mixer_send",
        description: "List, add, update, remove, or preview parallel Track-to-Return Sends.",
        actions: &[
            action("list", "mixer.send.list"),
            action("add", "mixer.send.add"),
            action("update", "mixer.send.update"),
            action("remove", "mixer.send.remove"),
            action("preview", "mixer.send.preview"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "mixer_sidechain",
        description: "List, add, update, remove, or preview sidechain routes to a device. A route feeds a Track into an effect's auxiliary input and lowers no level by itself; ducking is Track volume automation (automation tool, or mix.ducking in a Score).",
        actions: &[
            action("list", "mixer.sidechain.list"),
            action("add", "mixer.sidechain.add"),
            action("update", "mixer.sidechain.update"),
            action("remove", "mixer.sidechain.remove"),
            action("preview", "mixer.sidechain.preview"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "automation",
        description: "List, read, replace, clear, or preview timeline automation lanes.",
        actions: &[
            action("list", "automation.list"),
            action("get", "automation.get"),
            action("evaluate", "automation.evaluate"),
            action("set", "automation.set"),
            action("clear", "automation.clear"),
            action("preview", "automation.preview"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "instrument",
        description: "Create an Instrument Track with its assignment atomically, assign Instruments to existing Tracks, and edit Instrument MIDI settings or VST3 instrument slots.",
        actions: &[
            action("save", "instrument.save"),
            action("export", "instrument.export"),
            action("create_track", "instrument.track.create"),
            action("apply", "instrument.apply"),
            action("midi_get", "instrument.midi.get"),
            action("midi_set", "instrument.midi.set"),
            action("vst3_set", "instrument.vst3.set"),
            action("clear", "instrument.clear"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "instrument_library",
        description: "List the Instrument Library and update favorites, categories, and tags.",
        actions: &[
            action("list", "library.instrument.list"),
            action("favorite_set", "library.instrument.favorite.set"),
            action("category_list", "library.instrument.category.list"),
            action("category_set", "library.instrument.category.set"),
            action("tags_set", "library.instrument.tags.set"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "instrument_collection",
        description: "List, create, rename, delete, and update memberships of Instrument collections.",
        actions: &[
            action("list", "library.instrument.collection.list"),
            action("create", "library.instrument.collection.create"),
            action("rename", "library.instrument.collection.rename"),
            action("delete", "library.instrument.collection.delete"),
            action(
                "membership_set",
                "library.instrument.collection.membership.set",
            ),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "preview_audio",
        description: "Start or stop live preview of an Asset or Instrument.",
        actions: &[
            action("asset_start", "asset.preview"),
            action("asset_stop", "asset.stop-preview"),
            action("instrument_start", "instrument.preview"),
            action("instrument_stop", "instrument.preview.stop"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "effect",
        description: "Add, remove, or reorder effects on a Track, Bus, or Master chain.",
        actions: &[
            action("add", "effect.add"),
            action("remove", "effect.remove"),
            action("reorder", "effect.reorder"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "device",
        description: "Inspect a device, bypass it, or list, read, format, and set plugin parameters.",
        actions: &[
            action("inspect", "device.inspect"),
            action("bypass", "device.bypass"),
            action("parameter_list", "device.parameter.list"),
            action("parameter_get", "device.parameter.get"),
            action("parameter_format", "device.parameter.format"),
            action("parameter_set", "device.parameter.set"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "plugin_catalog",
        description: "List installed plugins, scan synchronously, start a background scan, set whether a plugin synthesizes in wall-clock time, or set whether it sings from its own score. realtime takes pluginId and warmUpSeconds (0 to 60; omit to clear): any render whose signal path loads a marked plugin runs at 1.0x after the longest warm-up. own_score takes pluginId and playsOwnScore: Tracks hosting a marked plugin (one that would play incoming notes as an audition sound) send it no MIDI clip notes, while the notes stay in the Project; reopen the Project or retry the audio projection to apply it to playback. A scan keeps both marks.",
        actions: &[
            action("list", "plugin.catalog.list"),
            action("realtime", "plugin.catalog.realtime"),
            action("own_score", "plugin.catalog.own-score"),
            action("scan", "plugin.scan"),
            action("scan_start", "plugin.scan.start"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "plugin_preset",
        description: "List plugin presets, read one preset, or select a preset.",
        actions: &[
            action("list", "plugin.preset.list"),
            action("get", "plugin.preset.get"),
            action("set", "plugin.preset.set"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "plugin_state",
        description: "Read, replace, or import a saved VST3 device state. For JUCE plugins, inspect shows the decoded structure, read returns one value, and patch edits ValueTree properties or embedded XML in place, so a large state never has to pass through the call.",
        actions: &[
            action("get", "plugin.state.get"),
            action("set", "plugin.state.set"),
            action("import", "plugin.state.import"),
            action("inspect", "plugin.state.inspect"),
            action("read", "plugin.state.read"),
            action("patch", "plugin.state.patch"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "plugin_ui",
        description: "Open a plugin editor on a Project device or audition a plugin outside the Project.",
        actions: &[
            action("editor_open", "plugin.editor.open"),
            action("audition_open", "plugin.audition.open"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "asset",
        description: "Import Standard MIDI Files, search the Library, update Asset tags, or list related Assets.",
        actions: &[
            action("import_midi", "asset.import-midi"),
            action("search", "asset.search"),
            action("update", "asset.update"),
            action("related", "asset.related"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "missing",
        description: "List missing Assets and plugins, relink or replace them, or disable a missing plugin.",
        actions: &[
            action("list", "missing.list"),
            action("relink", "missing.relink"),
            action("disable_plugin", "missing.disable-plugin"),
            action("replace_plugin", "missing.replace-plugin"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "record",
        description: "Control recording and manage recorded takes, including listing, renaming, archiving, promoting, tagging, deleting, and duplicate detection.",
        actions: &[
            action("punch_set", "record.punch.set"),
            action("start", "record.start"),
            action("stop", "record.stop"),
            action("status", "record.status"),
            action("list", "record.list"),
            action("rename", "record.rename"),
            action("archive", "record.archive"),
            action("promote", "record.promote"),
            action("tag", "record.tag"),
            action("delete", "record.delete"),
            action("duplicates", "record.duplicates"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "take",
        description: "Activate a recorded take, place a separate Clip, select an audio take variant, or run take comparison.",
        actions: &[
            action("activate", "take.activate"),
            action("place_separate_clip", "take.place-separate-clip"),
            action("variant_set", "clip.audio.take-variant.set"),
            action("comparison_start", "take.comparison.start"),
            action("comparison_switch", "take.comparison.switch"),
            action("comparison_stop", "take.comparison.stop"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "render",
        description: "Start a Render, stem, remix, or capture job, export or list completed renders, or delete one managed Render. remix re-renders the mix from a stems Render (renderId) with optional gainDb or pan changes on some Tracks (tracks), without loading their plugins: each stem plays in place of its Track through the current Buses, Sends, and Master, and the result is a normal Render in the history. range selects a part inside what the stems cover, and without it the remix covers all of them. Gain and pan are applied on top of what the stem contains; Sends taken before the fader, a changed pan (a balance on the panned stem), and Sidechain sources are approximations, and when the stems start in the middle of the song, the reverb tails and dynamics state of the Buses and Master build up from there. capture writes aligned WAVs of any Tracks, Buses, the Master (targets, allTracks, allBuses), and of positions inside an effect chain in one pass: compare effectInput with effectOutput of one effect to judge what it does to level and spectrum, and use trackSource for a Track before its effects (processed recordings join after the effects and are not part of it). gainReduction or allGainReductions also records how far compressors, gates, and limiters pull the level down, as a time series beside the WAVs and as peakDb, averageDb, and activeRatio for the whole range and each Score section, which shows where dynamics work too hard or not at all. Riffra decides the pacing from the plugins the rendered signal path loads: real-time (1.0x, with the longest warm-up) when the plugin catalog marks one of them as synthesizing in wall-clock time (plugin_catalog realtime), otherwise as fast as possible, so a render without the vocal Track is fast. options.renderMode forces a mode for inspection, and offline on such a path is rejected. Each result's pacing reports the mode, the warm-up, and the plugins that required real-time. start, stems, remix, and capture first reflect what the linked Score file and the files it reads hold now, and fail with details.reason scoreNotReflected and its diagnostics when that is impossible; allowStaleScore renders the song without those changes instead and says so in the result's warnings.",
        actions: &[
            action("start", "render.start"),
            action("stems", "render.stems"),
            action("remix", "render.remix"),
            action("capture", "render.capture"),
            action("export", "render.export"),
            action("list", "render.list"),
            action("delete", "render.delete"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "render_settings",
        description: "Read or update the active Project's render settings. set takes any fields of the MixdownSettings object from get and keeps the omitted ones.",
        actions: &[
            action("get", "render.settings.get"),
            action("set", "render.settings.set"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "job",
        description: "Read or cancel a background job. Wait polls job.get until a terminal state or a timeout without cancelling the job. A realtime render takes at least the duration of its rendered range, so an explicit timeout must allow for it.",
        actions: &[
            action("get", "job.get"),
            action("cancel", "job.cancel"),
            action("wait", "job.get"),
        ],
        read_only: false,
        destructive: true,
    },
    ToolDef {
        name: "analysis",
        description: "Inspect an Asset or WAV file, or start a background loudness measurement job.",
        actions: &[
            action("inspect", "analysis.inspect"),
            action("measure", "analysis.measure"),
            action("levels", "analysis.levels"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "transport",
        description: "Play, pause, stop, return to the start, seek, or set the transport loop range.",
        actions: &[
            action("play", "transport.play"),
            action("pause", "transport.pause"),
            action("stop", "transport.stop"),
            action("go_to_start", "transport.go-to-start"),
            action("seek", "transport.seek"),
            action("loop_set", "transport.loop.set"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "midi",
        description: "Enable or disable live MIDI listening, send raw MIDI, target live input, or panic all notes.",
        actions: &[
            action("listening_enable", "midi.listening.enable"),
            action("listening_disable", "midi.listening.disable"),
            action("send", "midi.send"),
            action("target_set", "midi.target.set"),
            action("panic", "midi.panic"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "audio",
        description: "Inspect audio status and diagnostics, probe devices, recover audio, and inspect or retry runtime projection.",
        actions: &[
            action("status", "audio.status"),
            action("diagnostics", "audio.diagnostics"),
            action("probe", "audio.probe"),
            action("probe_channels", "audio.probe-channels"),
            action("recover", "audio.recover"),
            action("startup_retry", "audio.startup-retry"),
            action("projection_get", "audio.projection.get"),
            action("projection_retry", "audio.projection.retry"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "audio_driver",
        description: "Read or change the native audio driver configuration.",
        actions: &[
            action("get", "audio.driver.get"),
            action("set", "audio.driver.set"),
        ],
        read_only: false,
        destructive: false,
    },
    ToolDef {
        name: "audio_safety",
        description: "Engage emergency mute, or reset feedback or output overload protection.",
        actions: &[
            action("emergency_mute", "audio.emergency-mute"),
            action(
                "feedback_protection_reset",
                "audio.feedback-protection.reset",
            ),
            action("output_overload_reset", "audio.output-overload.reset"),
        ],
        read_only: false,
        destructive: false,
    },
];

/// A callable tool with its compiled input validators.
pub(crate) struct ToolSpec {
    pub(crate) definition: &'static ToolDef,
    pub(crate) tool: Tool,
    action_validators: Vec<ActionValidator>,
}

struct ActionValidator {
    action: Option<&'static str>,
    validator: Arc<jsonschema::Validator>,
}

impl ToolSpec {
    pub(crate) fn action_validator_arc(
        &self,
        action: Option<&str>,
    ) -> Option<Arc<jsonschema::Validator>> {
        self.action_validators
            .iter()
            .find(|validator| validator.action == action)
            .map(|validator| Arc::clone(&validator.validator))
    }
}

struct ToolSchema {
    root: Value,
    actions: Vec<Value>,
}

/// Builds the fixed tool list and compiles each input schema once.
pub(crate) fn build_tools() -> Result<Vec<ToolSpec>, String> {
    TOOLS
        .iter()
        .map(|definition| {
            let schema = tool_input_schema(definition)?;
            jsonschema::Validator::new(&schema.root)
                .map_err(|error| format!("{} input schema is invalid: {error}", definition.name))?;
            let action_validators = definition
                .actions
                .iter()
                .zip(&schema.actions)
                .map(|(action, schema)| {
                    let validator = jsonschema::Validator::new(schema).map_err(|error| {
                        format!(
                            "{}.{} input schema is invalid: {error}",
                            definition.name,
                            action.action.unwrap_or("direct")
                        )
                    })?;
                    Ok(ActionValidator {
                        action: action.action,
                        validator: Arc::new(validator),
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            let input_schema: JsonObject = schema
                .root
                .as_object()
                .cloned()
                .ok_or_else(|| format!("{} input schema is not an object", definition.name))?;
            let mut tool = Tool::default();
            tool.name = definition.name.into();
            tool.description = Some(definition.description.into());
            tool.input_schema = Arc::new(input_schema);
            let mut annotations = ToolAnnotations::new();
            if definition.read_only {
                annotations.read_only_hint = Some(true);
            }
            annotations.destructive_hint = Some(definition.destructive);
            tool.annotations = Some(annotations);
            Ok(ToolSpec {
                definition,
                tool,
                action_validators,
            })
        })
        .collect()
}

fn tool_input_schema(definition: &'static ToolDef) -> Result<ToolSchema, String> {
    let mut generator = SchemaGenerator::default();
    let mut actions = Vec::new();
    for action in definition.actions {
        actions.push(action_branch(definition, action, &mut generator)?);
    }
    let mut definitions = generator.take_definitions(false);
    if definition.name == "session_edit" {
        constrain_batch_commands(&mut definitions)?;
    }
    let mut action_schemas = Vec::with_capacity(actions.len());
    for action in &actions {
        let mut action = action.clone();
        if !definitions.is_empty() {
            let Value::Object(object) = &mut action else {
                return Err(format!(
                    "{} action schema is not an object",
                    definition.name
                ));
            };
            object.insert("$defs".into(), Value::Object(definitions.clone()));
        }
        action_schemas.push(action);
    }
    advertise_field_files(&mut definitions, &actions);
    let mut root = Map::new();
    root.insert("type".into(), json!("object"));
    if definition.actions.len() == 1 && definition.actions[0].action.is_none() {
        let branch = actions[0].clone();
        let Value::Object(branch) = branch else {
            return Err(format!(
                "{} action schema is not an object",
                definition.name
            ));
        };
        root.extend(branch);
    } else {
        root.extend(action_selector(definition, &actions)?);
    }
    if !definitions.is_empty() {
        root.insert("$defs".into(), Value::Object(definitions));
    }
    Ok(ToolSchema {
        root: Value::Object(root),
        actions: action_schemas,
    })
}

/// Describes a multi-action tool as one flat object.
///
/// MCP clients do not reliably present a top-level `oneOf`, so the published
/// schema names every action in an enum and lists each action's params type.
/// The per-action schemas still validate every call exactly.
fn action_selector(
    definition: &'static ToolDef,
    actions: &[Value],
) -> Result<Map<String, Value>, String> {
    let mut params_by_action = Vec::with_capacity(actions.len());
    let mut params_schemas: Vec<Value> = Vec::new();
    for (action, branch) in definition.actions.iter().zip(actions) {
        let name = action
            .action
            .ok_or_else(|| format!("{} mixes direct and named actions", definition.name))?;
        let params = branch
            .pointer("/properties/params")
            .ok_or_else(|| format!("{}.{name} schema has no params", definition.name))?;
        let type_name = params
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix("#/$defs/"))
            .ok_or_else(|| {
                format!(
                    "{}.{name} params must reference a schema definition",
                    definition.name
                )
            })?;
        let optional = if params_optional(action) {
            " (optional)"
        } else {
            ""
        };
        params_by_action.push(format!("{name} -> {type_name}{optional}"));
        if !params_schemas.contains(params) {
            params_schemas.push(params.clone());
        }
    }
    let names = action_names(definition);
    let mut properties = Map::new();
    properties.insert(
        "action".into(),
        json!({
            "type": "string",
            "enum": names,
            "description": format!("Params type by action: {}.", params_by_action.join(", "))
        }),
    );
    properties.insert("params".into(), json!({ "anyOf": params_schemas }));
    if definition.actions.iter().any(action_targets_project) {
        properties.extend(expectation_properties());
    }
    let mut selector = Map::new();
    selector.insert("properties".into(), Value::Object(properties));
    selector.insert("required".into(), json!(["action"]));
    selector.insert("additionalProperties".into(), json!(false));
    Ok(selector)
}

fn action_targets_project(action: &ActionDef) -> bool {
    matches!(
        command_scope(action.command),
        Some(CommandScope::Project { .. })
    )
}

fn expectation_properties() -> Map<String, Value> {
    let mut properties = Map::new();
    properties.insert(
        "expectedProjectId".into(),
        json!({
            "type": "string",
            "description": "Require the command to run against this Project."
        }),
    );
    properties
}

/// Publishes the `<field>File` alternative of every JSON-valued top-level param.
///
/// Field files are read by the MCP server before validation, so only the published
/// schema names them; the per-action validators see the loaded values.
fn advertise_field_files(definitions: &mut Map<String, Value>, actions: &[Value]) {
    let params_types = actions
        .iter()
        .filter_map(|action| action.pointer("/properties/params/$ref"))
        .filter_map(Value::as_str)
        .filter_map(|reference| reference.strip_prefix("#/$defs/"))
        .map(str::to_owned)
        .collect::<std::collections::BTreeSet<_>>();
    for params_type in params_types {
        let json_valued = definitions
            .get(&params_type)
            .and_then(|params| params.get("properties"))
            .and_then(Value::as_object)
            .map(|properties| {
                properties
                    .iter()
                    .filter(|(_, schema)| is_json_valued(schema, definitions))
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let Some(Value::Object(params)) = definitions.get_mut(&params_type) else {
            continue;
        };
        for field in json_valued {
            if let Some(Value::Object(properties)) = params.get_mut("properties") {
                properties.insert(
                    format!("{field}{}", client::FIELD_FILE_SUFFIX),
                    json!({
                        "type": "string",
                        "description": format!(
                            "Path to a JSON file holding `{field}`; use instead of `{field}` for large input. Relative paths resolve against the MCP server's working directory."
                        )
                    }),
                );
            }
            if let Some(Value::Array(required)) = params.get_mut("required") {
                required.retain(|name| name != &Value::String(field.clone()));
            }
        }
    }
}

fn is_json_valued(schema: &Value, definitions: &Map<String, Value>) -> bool {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        return reference
            .strip_prefix("#/$defs/")
            .and_then(|name| definitions.get(name))
            .is_some_and(|definition| is_json_valued(definition, definitions));
    }
    if let Some(variants) = schema
        .get("anyOf")
        .or_else(|| schema.get("oneOf"))
        .and_then(Value::as_array)
    {
        return variants
            .iter()
            .any(|variant| is_json_valued(variant, definitions));
    }
    let structured = |kind: &Value| matches!(kind.as_str(), Some("array" | "object"));
    match schema.get("type") {
        Some(Value::Array(kinds)) => kinds.iter().any(structured),
        Some(kind) => structured(kind),
        None => schema.get("properties").is_some(),
    }
}

fn constrain_batch_commands(definitions: &mut Map<String, Value>) -> Result<(), String> {
    let operation_name = {
        let session_apply = definitions
            .get("SessionApplyParams")
            .ok_or_else(|| "session.apply schema is missing SessionApplyParams".to_owned())?;
        session_apply
            .get("properties")
            .and_then(Value::as_object)
            .and_then(|properties| properties.get("operations"))
            .and_then(|operations| operations.get("items"))
            .and_then(|items| items.get("$ref"))
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix("#/$defs/"))
            .ok_or_else(|| {
                "session.apply operations schema is missing its item reference".to_owned()
            })?
            .to_owned()
    };
    let command = definitions
        .get_mut(&operation_name)
        .and_then(|operation| operation.get_mut("properties"))
        .and_then(Value::as_object_mut)
        .and_then(|properties| properties.get_mut("command"))
        .and_then(Value::as_object_mut)
        .ok_or_else(|| format!("{operation_name} schema is missing its command property"))?;
    command.insert(
        "enum".into(),
        Value::Array(
            batchable_command_names()
                .map(|name| Value::String(name.to_owned()))
                .collect(),
        ),
    );
    Ok(())
}

fn action_branch(
    tool: &'static ToolDef,
    action: &'static ActionDef,
    generator: &mut SchemaGenerator,
) -> Result<Value, String> {
    let mut properties = Map::new();
    if let Some(action_name) = action.action {
        properties.insert("action".into(), json!({ "const": action_name }));
        properties.insert(
            "params".into(),
            if tool.name == "job" && action_name == "wait" {
                generator.definitions_mut().insert(
                    "JobWaitParams".into(),
                    json!({
                    "type": "object",
                    "description": "Job reference and optional wait budget.",
                    "properties": {
                        "id": { "type": "string", "description": "Background job ID." },
                        "timeoutMs": {
                            "type": "integer",
                            "minimum": 0,
                            "description": "Maximum time to wait in milliseconds; omit to wait indefinitely."
                        }
                    },
                    "required": ["id"],
                    "additionalProperties": false
                    }),
                );
                json!({ "$ref": "#/$defs/JobWaitParams" })
            } else {
                command_params_subschema(action.command, generator)
                    .ok_or_else(|| {
                        format!(
                            "{}.{} references unknown command {}",
                            tool.name,
                            action_name,
                            action.command
                        )
                    })?
                    .to_value()
            },
        );
    } else {
        let allows_omitted = command_params_allow_omitted(action.command).ok_or_else(|| {
            format!(
                "{} references unknown command {}",
                tool.name, action.command
            )
        })?;
        let params = command_params_subschema(action.command, generator)
            .ok_or_else(|| {
                format!(
                    "{} references unknown command {}",
                    tool.name, action.command
                )
            })?
            .to_value();
        if !allows_omitted {
            properties.insert("params".into(), params);
        }
    }
    if action_targets_project(action) {
        properties.extend(expectation_properties());
    }
    let mut required = Vec::new();
    if action.action.is_some() {
        required.push(json!("action"));
    }
    if properties.contains_key("params") && !params_optional(action) {
        required.push(json!("params"));
    }
    let mut branch = Map::new();
    branch.insert("type".into(), json!("object"));
    branch.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        branch.insert("required".into(), Value::Array(required));
    }
    branch.insert("additionalProperties".into(), json!(false));
    Ok(Value::Object(branch))
}

fn params_optional(action: &ActionDef) -> bool {
    command_params_allow_omitted(action.command).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use riffra_api::{command_names, command_params_allow_omitted};

    #[test]
    fn the_tool_surface_matches_the_fixed_design() {
        // Arrange
        let expected = [
            "host_info",
            "host_shutdown",
            "project",
            "project_delete",
            "score",
            "session_read",
            "session_edit",
            "history",
            "track",
            "track_input",
            "clip_audio",
            "clip_midi",
            "clip_midi_note",
            "clip_midi_event",
            "clip_edit",
            "music_note",
            "music_midi",
            "music_timebase",
            "music_structure",
            "music_harmony",
            "music_phrase",
            "mixer",
            "mixer_bus",
            "mixer_send",
            "mixer_sidechain",
            "automation",
            "instrument",
            "instrument_library",
            "instrument_collection",
            "preview_audio",
            "effect",
            "device",
            "plugin_catalog",
            "plugin_preset",
            "plugin_state",
            "plugin_ui",
            "asset",
            "missing",
            "record",
            "take",
            "render",
            "render_settings",
            "job",
            "analysis",
            "transport",
            "midi",
            "audio",
            "audio_driver",
            "audio_safety",
        ];

        // Act
        let names: Vec<_> = TOOLS.iter().map(|tool| tool.name).collect();

        // Assert
        assert_eq!(names, expected);
        let actions: Vec<_> = TOOLS.iter().flat_map(|tool| tool.actions.iter()).collect();
        let commands: std::collections::HashSet<_> =
            actions.iter().map(|action| action.command).collect();
        let public_commands: std::collections::HashSet<_> =
            command_names().iter().copied().collect();
        let mut unused = public_commands
            .difference(&commands)
            .copied()
            .collect::<Vec<_>>();
        unused.sort_unstable();
        assert_eq!(
            unused,
            [
                "audition.start",
                "audition.stop",
                "clip.midi.note.add",
                "clip.midi.note.clear",
                "clip.midi.note.update",
                "device.parameter.preview",
                "effect.native.preview",
                "effect.native.set",
                "instrument.list",
                "project.visual-snapshot",
                "rig.create",
                "rig.delete",
                "rig.duplicate",
                "rig.editor.open",
                "rig.effect.add",
                "rig.effect.move",
                "rig.effect.native.set",
                "rig.effect.parameter.list",
                "rig.effect.remove",
                "rig.effect.update",
                "rig.list",
                "rig.start",
                "rig.stop",
                "rig.update",
            ]
        );
        for tool in TOOLS {
            for action in tool.actions {
                assert!(
                    command_params_allow_omitted(action.command).is_some(),
                    "{} references {}",
                    tool.name,
                    action.command
                );
            }
        }
        let job = TOOLS.iter().find(|tool| tool.name == "job").unwrap();
        assert_eq!(
            job.actions
                .iter()
                .map(|action| action.action)
                .collect::<Vec<_>>(),
            [Some("get"), Some("cancel"), Some("wait")]
        );
    }

    #[test]
    fn destructive_hints_mark_tools_that_remove_or_replace_state() {
        // Arrange
        let expected = [
            "host_shutdown",
            "project_delete",
            "session_edit",
            "history",
            "track",
            "track_input",
            "clip_audio",
            "clip_midi",
            "clip_midi_note",
            "clip_midi_event",
            "clip_edit",
            "music_note",
            "music_timebase",
            "music_structure",
            "music_harmony",
            "mixer_bus",
            "mixer_send",
            "mixer_sidechain",
            "automation",
            "instrument",
            "instrument_collection",
            "effect",
            "plugin_catalog",
            "plugin_preset",
            "plugin_state",
            "missing",
            "record",
            "render",
            "job",
        ];

        // Act
        let destructive: Vec<_> = TOOLS
            .iter()
            .filter(|tool| tool.destructive)
            .map(|tool| tool.name)
            .collect();

        // Assert
        assert_eq!(destructive, expected);
        for tool in TOOLS {
            assert!(
                !(tool.read_only && tool.destructive),
                "{} cannot be both read-only and destructive",
                tool.name
            );
        }
    }

    #[test]
    fn every_tool_schema_reference_resolves_inside_its_own_definitions() {
        // Arrange
        let tools = build_tools().unwrap();

        // Act / Assert
        for tool in tools {
            let schema = Value::Object((*tool.tool.input_schema).clone());
            let mut references = Vec::new();
            collect_references(&schema, &mut references);
            for reference in references {
                let pointer = reference.strip_prefix('#').unwrap_or(&reference);
                assert!(
                    schema.pointer(pointer).is_some(),
                    "{} has an unresolved reference {reference}",
                    tool.tool.name
                );
            }
        }
    }

    #[test]
    fn every_action_schema_reference_resolves_inside_its_own_definitions() {
        // Arrange / Act / Assert
        for definition in TOOLS {
            let schema = tool_input_schema(definition).unwrap();
            for (index, action) in schema.actions.iter().enumerate() {
                let mut references = Vec::new();
                collect_references(action, &mut references);
                for reference in references {
                    let pointer = reference.strip_prefix('#').unwrap_or(&reference);
                    assert!(
                        action.pointer(pointer).is_some(),
                        "{} action {index} has an unresolved reference {reference}",
                        definition.name
                    );
                }
            }
        }
    }

    fn collect_references(value: &Value, references: &mut Vec<String>) {
        match value {
            Value::Object(object) => {
                if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
                    references.push(reference.to_owned());
                }
                for value in object.values() {
                    collect_references(value, references);
                }
            }
            Value::Array(values) => {
                for value in values {
                    collect_references(value, references);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn action_validator_reports_the_nested_field_path() {
        // Arrange
        let tools = build_tools().unwrap();
        let tool = tools
            .iter()
            .find(|tool| tool.tool.name == "clip_audio")
            .unwrap();
        let action = tool.definition.action("update").unwrap();
        let validator = tool.action_validator_arc(action.action).unwrap();

        // Act
        let input = json!({
            "action": "update",
            "params": {"clipId": "clip:1", "patch": {"muted": "yes"}}
        });
        let error = validator.iter_errors(&input).next().unwrap();

        // Assert
        assert_eq!(error.instance_path().to_string(), "/params/patch/muted");
    }

    #[test]
    fn effect_add_forwards_native_effects_with_their_catalog_labels() {
        // Arrange
        let tools = build_tools().unwrap();
        let tool = tools
            .iter()
            .find(|tool| tool.tool.name == "effect")
            .unwrap();
        let action = tool.definition.action("add").unwrap();
        let validator = tool.action_validator_arc(action.action).unwrap();
        let input = json!({
            "action": "add",
            "params": {
                "owner": {"kind": "track", "id": "track:1"},
                "native": {
                    "effectType": {"kind": "delay"},
                    "params": {"routing": "ping_pong", "note_division": "1/8d"}
                }
            }
        });
        let unknown_kind = json!({
            "action": "add",
            "params": {"owner": {"kind": "master"}, "native": {"effectType": {"kind": "distortion"}}}
        });
        let missing_mode = json!({
            "action": "add",
            "params": {"owner": {"kind": "master"}, "native": {"effectType": {"kind": "reverb"}}}
        });
        let modeful = json!({
            "action": "add",
            "params": {
                "owner": {"kind": "master"},
                "native": {
                    "effectType": {"kind": "saturator", "mode": "wavefold"},
                    "params": {"stages": "3", "drive_db": 6}
                }
            }
        });

        // Act
        let decoded = client::decode_client_command(action.command, input["params"].clone());

        // Assert
        assert!(
            validator.is_valid(&input),
            "{:?}",
            validator.iter_errors(&input).collect::<Vec<_>>()
        );
        assert!(!validator.is_valid(&unknown_kind));
        assert!(
            !validator.is_valid(&missing_mode),
            "a modeful kind declares its mode in a canonical command"
        );
        assert!(
            validator.is_valid(&modeful),
            "{:?}",
            validator.iter_errors(&modeful).collect::<Vec<_>>()
        );
        let modeful_decoded =
            client::decode_client_command(action.command, modeful["params"].clone());
        let modeful_decoded = serde_json::to_value(modeful_decoded.unwrap()).unwrap();
        assert_eq!(
            modeful_decoded["params"]["native"]["effectType"],
            json!({"kind": "saturator", "mode": "wavefold"})
        );
        assert_eq!(
            modeful_decoded["params"]["native"]["params"],
            json!({"stages": "3", "drive_db": 6.0})
        );
        let decoded = serde_json::to_value(decoded.unwrap()).unwrap();
        assert_eq!(decoded["command"], "effect.add");
        assert_eq!(
            decoded["params"]["native"]["effectType"],
            json!({"kind": "delay"})
        );
        assert_eq!(
            decoded["params"]["native"]["params"],
            json!({"routing": "ping_pong", "note_division": "1/8d"})
        );
    }

    #[test]
    fn json_valued_params_publish_a_field_file_alternative() {
        // Arrange
        let tools = build_tools().unwrap();
        let music_note = tools
            .iter()
            .find(|tool| tool.tool.name == "music_note")
            .unwrap();
        let insert = music_note.tool.input_schema["$defs"]["MusicalNoteInsertParams"].clone();
        let validator = music_note.action_validator_arc(Some("insert")).unwrap();
        let notes_file =
            std::env::temp_dir().join(format!("riffra-mcp-notes-{}.json", std::process::id()));
        std::fs::write(
            &notes_file,
            r#"[{"pitch":"C4","position":"1:1","duration":"1/4"}]"#,
        )
        .unwrap();
        let mut input = json!({
            "action": "insert",
            "params": {"clipId": "midi-clip:1", "notesFile": notes_file}
        });

        // Act
        let resolved = client::resolve_field_files("music.note.insert", &mut input["params"]);
        std::fs::remove_file(&notes_file).unwrap();

        // Assert
        assert!(insert["properties"]["notesFile"].is_object());
        assert!(insert["properties"]["clipIdFile"].is_null());
        assert!(
            !insert["required"]
                .as_array()
                .unwrap()
                .contains(&json!("notes"))
        );
        resolved.unwrap();
        assert!(validator.is_valid(&input), "{input}");
    }

    #[test]
    fn render_schema_publishes_and_forwards_the_render_mode() {
        // Arrange
        let tools = build_tools().unwrap();
        let render = tools
            .iter()
            .find(|tool| tool.tool.name == "render")
            .unwrap();
        let start = json!({
            "action": "start",
            "params": {
                "options": {
                    "range": {"kind": "entireArrangement"},
                    "normalize": false,
                    "trackId": null,
                    "renderMode": "realtime",
                    "outputPath": null
                }
            }
        });

        // Act
        let encoded = serde_json::to_value(
            client::decode_client_command("render.start", start["params"].clone()).unwrap(),
        )
        .unwrap();
        let schema = Value::Object((*render.tool.input_schema).clone());
        let modes = schema
            .pointer("/$defs/RenderMode/oneOf")
            .and_then(Value::as_array)
            .map(|variants| {
                variants
                    .iter()
                    .filter_map(|variant| variant["const"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            });
        let mut fast = start.clone();
        fast["params"]["options"]["renderMode"] = json!("fast");

        // Assert
        assert_eq!(
            modes,
            Some(vec!["offline".to_owned(), "realtime".to_owned()])
        );
        assert!(
            render
                .action_validator_arc(Some("start"))
                .unwrap()
                .is_valid(&start)
        );
        assert_eq!(encoded["params"]["options"]["renderMode"], "realtime");
        assert!(
            !render
                .action_validator_arc(Some("start"))
                .unwrap()
                .is_valid(&fast)
        );
    }

    #[test]
    fn session_apply_schema_lists_batchable_commands() {
        // Arrange
        let definition = TOOLS
            .iter()
            .find(|tool| tool.name == "session_edit")
            .unwrap();
        let schema = tool_input_schema(definition).unwrap().root;
        let commands = schema
            .pointer("/$defs/BatchOperation/properties/command/enum")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect::<Vec<_>>();
        let expected = batchable_command_names().collect::<Vec<_>>();

        // Act / Assert
        assert_eq!(commands, expected);
        assert!(commands.contains(&"track.add"));
        assert!(commands.contains(&"clip.midi.create"));
        assert!(commands.contains(&"music.note.insert"));
        assert!(!commands.contains(&"session.apply"));
        assert!(!commands.contains(&"track.list"));
        assert!(!commands.contains(&"render.start"));
    }

    #[test]
    fn session_apply_validator_rejects_non_batchable_commands() {
        // Arrange
        let tools = build_tools().unwrap();
        let tool = tools
            .iter()
            .find(|tool| tool.tool.name == "session_edit")
            .unwrap();
        let validator = tool.action_validator_arc(Some("apply")).unwrap();
        let input = |command: &str| {
            json!({
                "action": "apply",
                "params": {"operations": [{"command": command, "params": {}}]}
            })
        };

        // Act / Assert
        assert!(validator.is_valid(&input("track.add")));
        assert!(!validator.is_valid(&input("track.list")));
        assert!(!validator.is_valid(&input("session.apply")));
    }

    #[test]
    fn published_schemas_name_every_action_without_a_top_level_choice() {
        // Arrange
        let tools = build_tools().unwrap();

        // Act / Assert
        for tool in &tools {
            let schema = &tool.tool.input_schema;
            assert!(!schema.contains_key("oneOf"), "{}", tool.tool.name);
            let names = action_names(tool.definition);
            if names.is_empty() {
                continue;
            }
            let listed = schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(listed, names, "{}", tool.tool.name);
        }
        let device = tools
            .iter()
            .find(|tool| tool.tool.name == "device")
            .unwrap();
        assert!(
            device.tool.input_schema["properties"]["action"]["description"]
                .as_str()
                .unwrap()
                .contains("parameter_set -> DeviceParameterSetParams")
        );
        assert!(device
            .action_validator_arc(Some("parameter_set"))
            .unwrap()
            .is_valid(&json!({
                "action": "parameter_set",
                "params": {"owner": {"kind": "master"}, "deviceId": "d", "parameterIndex": 0, "value": 0.5}
            })));
        assert!(device.action_validator_arc(Some("setParameter")).is_none());
    }

    #[test]
    fn unknown_actions_name_the_valid_ones() {
        // Arrange
        let device = TOOLS.iter().find(|tool| tool.name == "device").unwrap();
        let arguments = json!({"action": "set"}).as_object().unwrap().clone();

        // Act
        let error = resolve_action(device, &arguments).err().unwrap();

        // Assert
        assert!(error.contains("expected one of inspect"), "{error}");
        assert!(error.contains("parameter_set"), "{error}");
    }

    #[test]
    fn schemas_enforce_action_and_params_structure() {
        // Arrange
        let tools = build_tools().unwrap();
        let tool = |name: &str| {
            let tool = tools.iter().find(|tool| tool.tool.name == name).unwrap();
            move |input: Value| {
                let arguments = input.as_object().unwrap();
                resolve_action(tool.definition, arguments)
                    .ok()
                    .and_then(|action| tool.action_validator_arc(action.action))
                    .is_some_and(|validator| validator.is_valid(&input))
            }
        };

        // Act / Assert
        assert!(tool("clip_audio")(json!({
            "action": "list"
        })));
        assert!(tool("clip_audio")(json!({
            "action": "update",
            "params": {"clipId": "clip:1", "patch": {"muted": true}}
        })));
        assert!(!tool("clip_audio")(json!({
            "action": "update"
        })));
        assert!(!tool("clip_audio")(json!({
            "action": "unknown"
        })));
        assert!(!tool("clip_audio")(json!({
            "action": "list",
            "unexpected": true
        })));
        assert!(tool("host_shutdown")(json!({})));
        assert!(!tool("host_shutdown")(json!({
            "params": {}
        })));
        assert!(tool("job")(json!({
            "action": "wait",
            "params": {"id": "job:1", "timeoutMs": 1000}
        })));
        assert!(!tool("job")(json!({
            "action": "wait",
            "params": {"id": "job:1", "timeoutMs": -1}
        })));
    }
}
