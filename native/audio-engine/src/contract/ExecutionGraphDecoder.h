#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <optional>
#include <set>
#include <tuple>
#include <type_traits>
#include <utility>
#include <vector>

#include "ExecutionGraph.h"
#include "generated/ExecutionGraph.gen.hpp"

namespace riffra {

namespace contract_detail {

inline bool failGraph(juce::String& error, const juce::String& path, const juce::String& message) {
    if (error.isEmpty()) error = path.isEmpty() ? message : path + ": " + message;
    return false;
}

inline TrackKindSpec projectTrackKind(const wire::GraphTrackKind kind) noexcept {
    switch (kind) {
        case wire::GraphTrackKind::audio:
            return TrackKindSpec::audio;
        case wire::GraphTrackKind::instrument:
            return TrackKindSpec::instrument;
    }
    return TrackKindSpec::audio;
}

inline FadeShapeSpec projectFadeShape(const wire::GraphFadeShape shape) noexcept {
    switch (shape) {
        case wire::GraphFadeShape::linear:
            return FadeShapeSpec::linear;
        case wire::GraphFadeShape::equalPower:
            return FadeShapeSpec::equalPower;
        case wire::GraphFadeShape::smooth:
            return FadeShapeSpec::smooth;
    }
    return FadeShapeSpec::linear;
}

inline TakeVariantSpec projectTakeVariant(const wire::GraphTakeVariant variant) noexcept {
    return variant == wire::GraphTakeVariant::processed ? TakeVariantSpec::processed
                                                        : TakeVariantSpec::raw;
}

inline MidiEventKindSpec projectMidiEventKind(const wire::GraphMidiEventKind kind) noexcept {
    switch (kind) {
        case wire::GraphMidiEventKind::controlChange:
            return MidiEventKindSpec::controlChange;
        case wire::GraphMidiEventKind::pitchBend:
            return MidiEventKindSpec::pitchBend;
        case wire::GraphMidiEventKind::channelPressure:
            return MidiEventKindSpec::channelPressure;
    }
    return MidiEventKindSpec::controlChange;
}

inline SendPositionSpec projectSendPosition(const wire::SendPosition position) noexcept {
    return position == wire::SendPosition::preFader ? SendPositionSpec::preFader
                                                    : SendPositionSpec::postFader;
}

inline MixBusKindSpec projectMixBusKind(const wire::MixBusKind kind) noexcept {
    return kind == wire::MixBusKind::return_ ? MixBusKindSpec::returnBus : MixBusKindSpec::group;
}

inline MetronomeSoundSpec projectMetronomeSound(const wire::MetronomeSound sound) noexcept {
    return sound == wire::MetronomeSound::wood ? MetronomeSoundSpec::wood
                                               : MetronomeSoundSpec::beep;
}

inline juce::String panLawName(const wire::PanLaw law) {
    switch (law) {
        case wire::PanLaw::equalPower:
            return "equalPower";
        case wire::PanLaw::unityCenterStereo:
            return "unityCenterStereo";
        case wire::PanLaw::linearBalance:
            return "linearBalance";
    }
    return "equalPower";
}

inline RenderMode projectRenderMode(const wire::RenderMode mode) noexcept {
    return mode == wire::RenderMode::realtime ? RenderMode::realtime : RenderMode::offline;
}

inline PluginStateSpec projectPluginState(const wire::GraphPluginState& state) {
    PluginStateSpec result;
    result.stateFilePath = state.stateFilePath;
    result.parameterValues = state.parameterValues;
    result.bypassed = state.bypassed;
    result.programIndex = state.programIndex;
    result.acknowledgedEditToken = state.acknowledgedEditToken;
    return result;
}

inline InternalEffectModeSpec projectCompressorMode(const wire::CompressorMode mode) noexcept {
    switch (mode) {
        case wire::CompressorMode::clean:
            return InternalEffectModeSpec::clean;
        case wire::CompressorMode::character:
            return InternalEffectModeSpec::character;
    }
    return InternalEffectModeSpec::clean;
}

inline InternalEffectModeSpec projectSaturatorMode(const wire::SaturatorMode mode) noexcept {
    switch (mode) {
        case wire::SaturatorMode::tape:
            return InternalEffectModeSpec::tape;
        case wire::SaturatorMode::drive:
            return InternalEffectModeSpec::drive;
        case wire::SaturatorMode::wavefold:
            return InternalEffectModeSpec::wavefold;
    }
    return InternalEffectModeSpec::tape;
}

inline InternalEffectModeSpec projectReverbMode(const wire::ReverbMode mode) noexcept {
    switch (mode) {
        case wire::ReverbMode::plate:
            return InternalEffectModeSpec::plate;
        case wire::ReverbMode::room:
            return InternalEffectModeSpec::room;
        case wire::ReverbMode::ambient:
            return InternalEffectModeSpec::ambient;
    }
    return InternalEffectModeSpec::plate;
}

inline InternalEffectTypeSpec projectInternalEffectType(const wire::InternalEffectType& type) {
    InternalEffectTypeSpec result;
    std::visit(
        [&result](const auto& value) {
            using T = std::decay_t<decltype(value)>;
            if constexpr (std::is_same_v<T, wire::InternalEffectType::Eq>) {
                result.kind = InternalEffectKindSpec::eq;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Compressor>) {
                result.kind = InternalEffectKindSpec::compressor;
                result.mode = projectCompressorMode(value.mode);
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Gate>) {
                result.kind = InternalEffectKindSpec::gate;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Limiter>) {
                result.kind = InternalEffectKindSpec::limiter;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Utility>) {
                result.kind = InternalEffectKindSpec::utility;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::TransientShaper>) {
                result.kind = InternalEffectKindSpec::transient_shaper;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Filter>) {
                result.kind = InternalEffectKindSpec::filter;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Delay>) {
                result.kind = InternalEffectKindSpec::delay;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Phaser>) {
                result.kind = InternalEffectKindSpec::phaser;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Flanger>) {
                result.kind = InternalEffectKindSpec::flanger;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Tremolo>) {
                result.kind = InternalEffectKindSpec::tremolo;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Clipper>) {
                result.kind = InternalEffectKindSpec::clipper;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Saturator>) {
                result.kind = InternalEffectKindSpec::saturator;
                result.mode = projectSaturatorMode(value.mode);
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Bitcrusher>) {
                result.kind = InternalEffectKindSpec::bitcrusher;
                result.mode = InternalEffectModeSpec::none;
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Reverb>) {
                result.kind = InternalEffectKindSpec::reverb;
                result.mode = projectReverbMode(value.mode);
            } else if constexpr (std::is_same_v<T, wire::InternalEffectType::Chorus>) {
                result.kind = InternalEffectKindSpec::chorus;
                result.mode = InternalEffectModeSpec::none;
            } else {
                static_assert(sizeof(T) == 0, "native effect type has no engine projection");
            }
        },
        type.value);
    return result;
}

inline EffectDeviceSpec projectEffectDevice(const wire::GraphEffectDevice& device) {
    if (const auto* vst3 = std::get_if<wire::GraphEffectDevice::Vst3>(&device.value)) {
        Vst3EffectSpec result;
        result.id = vst3->id;
        result.path = vst3->path;
        result.state = projectPluginState(vst3->state);
        result.pluginIdentifier = vst3->pluginIdentifier.value_or(juce::String{});
        return result;
    }
    const auto& internal = std::get<wire::GraphEffectDevice::Internal>(device.value);
    NativeEffectSpec result;
    result.id = internal.id;
    result.effectType = projectInternalEffectType(internal.effectType);
    result.bypassed = internal.bypassed;
    result.parameterValues = internal.parameterValues;
    return result;
}

inline std::vector<EffectDeviceSpec> projectEffectDevices(
    const std::vector<wire::GraphEffectDevice>& devices) {
    std::vector<EffectDeviceSpec> result;
    result.reserve(devices.size());
    for (const auto& device : devices) result.push_back(projectEffectDevice(device));
    return result;
}

inline PlayableNotesSpec projectPlayableNotes(const wire::PlayableNotes& notes) {
    PlayableNotesSpec result;
    if (const auto* range = std::get_if<wire::PlayableNotes::Range>(&notes.value)) {
        result.kind = PlayableNotesKindSpec::range;
        result.start = range->start;
        result.end = range->end;
    } else {
        result.kind = PlayableNotesKindSpec::set;
        result.notes = std::get<wire::PlayableNotes::Set>(notes.value).notes;
    }
    return result;
}

inline InstrumentMidiSpec projectInstrumentMidi(const wire::InstrumentMidiSettings& midi) {
    InstrumentMidiSpec result;
    result.transposeSemitones = midi.transposeSemitones;
    if (midi.playableNotes.has_value())
        result.playableNotes = projectPlayableNotes(*midi.playableNotes);
    result.keyswitches.reserve(midi.keyswitches.size());
    for (const auto& key : midi.keyswitches) {
        InstrumentKeyswitchSpec entry;
        entry.note = key.note;
        entry.name = key.name;
        result.keyswitches.push_back(std::move(entry));
    }
    return result;
}

inline InstrumentSpec projectInstrument(const wire::GraphInstrument& instrument) {
    if (const auto* vst3 = std::get_if<wire::GraphInstrument::Vst3>(&instrument.value)) {
        Vst3InstrumentSpec result;
        result.id = vst3->id;
        result.path = vst3->path;
        result.state = projectPluginState(vst3->state);
        result.midi = projectInstrumentMidi(vst3->midi);
        result.playsOwnScore = vst3->playsOwnScore;
        result.pluginIdentifier = vst3->pluginIdentifier.value_or(juce::String{});
        return result;
    }
    const auto& internal = std::get<wire::GraphInstrument::Internal>(instrument.value);
    InternalInstrumentSpec result;
    result.id = internal.id;
    result.definitionJson = internal.definitionJson;
    result.definitionBaseDir = internal.definitionBaseDir;
    result.midi = projectInstrumentMidi(internal.midi);
    return result;
}

inline AudioClipSpec projectAudioClip(const wire::GraphAudioClip& clip) {
    AudioClipSpec result;
    result.id = clip.id;
    result.path = clip.path;
    result.sourceSampleRate = clip.sourceSampleRate;
    result.sourceStartFrame = clip.sourceStartFrame;
    result.sourceEndFrame = clip.sourceEndFrame;
    result.durationFrames = clip.durationFrames;
    result.durationSampleRate = clip.durationSampleRate;
    result.startTick = clip.startTick;
    result.fadeInFrames = clip.fadeInFrames;
    result.fadeOutFrames = clip.fadeOutFrames;
    result.fadeShape = projectFadeShape(clip.fadeShape);
    result.gainDb = clip.gainDb;
    result.pan = clip.pan;
    result.takeVariant = projectTakeVariant(clip.takeVariant);
    result.loopEnabled = clip.loopEnabled;
    result.muted = clip.muted;
    return result;
}

inline MidiNoteSpec projectMidiNote(const wire::GraphMidiNote& note) {
    MidiNoteSpec result;
    result.startTick = note.startTick;
    result.durationTicks = note.durationTicks;
    result.note = note.note;
    result.velocity = note.velocity;
    result.channel = note.channel;
    return result;
}

inline MidiEventSpec projectMidiEvent(const wire::GraphMidiEvent& event) {
    MidiEventSpec result;
    result.kind = projectMidiEventKind(event.kind);
    result.tick = event.tick;
    result.channel = event.channel;
    result.data1 = event.data1;
    result.data2 = event.data2;
    return result;
}

inline InstrumentControlEventSpec projectInstrumentControlEvent(
    const wire::InstrumentControlEvent& source) {
    InstrumentControlEventSpec result;
    result.id = source.id;
    result.tick = source.tick;
    result.sourceOrder = source.sourceOrder;
    std::visit(
        [&result](const auto& kind) {
            using T = std::decay_t<decltype(kind)>;
            if constexpr (std::is_same_v<T, wire::InstrumentControlEventKind::SustainPedal>) {
                result.type = "sustainPedal";
                result.down = kind.down;
            } else if constexpr (std::is_same_v<T, wire::InstrumentControlEventKind::PitchBend>) {
                result.type = "pitchBend";
                result.value = kind.value;
            } else if constexpr (std::is_same_v<T, wire::InstrumentControlEventKind::ModWheel>) {
                result.type = "modWheel";
                result.value = kind.value;
            } else if constexpr (std::is_same_v<T, wire::InstrumentControlEventKind::Aftertouch>) {
                result.type = "aftertouch";
                result.value = kind.value;
            } else if constexpr (std::is_same_v<
                                     T, wire::InstrumentControlEventKind::ParameterChange>) {
                result.type = "parameterChange";
                result.parameter = kind.parameter;
                result.value = kind.nativeValue;
            } else if constexpr (std::is_same_v<T,
                                                wire::InstrumentControlEventKind::ParameterRamp>) {
                result.type = "parameterRamp";
                result.parameter = kind.parameter;
                result.value = kind.fromValue;
                result.endValue = kind.toValue;
                result.durationTicks = kind.durationTicks;
            } else if constexpr (std::is_same_v<T, wire::InstrumentControlEventKind::KeySwitch>) {
                result.type = "keySwitch";
                result.note = kind.note;
                result.latch = kind.mode == wire::KeySwitchMode::latch;
                result.down = kind.down;
            } else {
                result.type = "controlChange";
                result.controllerNumber = kind.number;
                result.controllerValue = kind.value;
            }
        },
        source.kind.value);
    return result;
}

inline MidiClipSpec projectMidiClip(const wire::GraphMidiClip& clip) {
    MidiClipSpec result;
    result.id = clip.id;
    result.startTick = clip.startTick;
    result.durationTicks = clip.durationTicks;
    result.loopEnabled = clip.loopEnabled;
    result.muted = clip.muted;
    result.notes.reserve(clip.notes.size());
    for (const auto& note : clip.notes) result.notes.push_back(projectMidiNote(note));
    result.events.reserve(clip.events.size());
    for (const auto& event : clip.events) result.events.push_back(projectMidiEvent(event));
    result.instrumentControlEvents.reserve(clip.instrumentControlEvents.size());
    for (const auto& control : clip.instrumentControlEvents)
        result.instrumentControlEvents.push_back(projectInstrumentControlEvent(control));
    return result;
}

inline TrackSpec projectTrack(const wire::GraphTrack& track) {
    TrackSpec result;
    result.id = track.id;
    result.kind = projectTrackKind(track.kind);
    result.gainDb = track.gainDb;
    result.pan = track.pan;
    result.muted = track.muted;
    result.solo = track.solo;
    result.panLaw = panLawName(track.panLaw);
    result.externalAudioSourceTrackIds = track.externalAudioSourceTrackIds;
    result.outputBusId = track.outputBusId;
    result.armed = track.armed;
    result.monitorInput = track.monitorInput;
    if (track.audioInput.has_value()) {
        AudioInputSpec input;
        input.channelIndex = track.audioInput->channelIndex;
        result.audioInput = input;
    }
    result.midiInput.deviceId = track.midiInput.deviceId;
    result.midiInput.channel = track.midiInput.channel;
    result.effects = projectEffectDevices(track.effects);
    if (track.instrument.has_value()) result.instrument = projectInstrument(*track.instrument);
    result.audioClips.reserve(track.audioClips.size());
    for (const auto& clip : track.audioClips) result.audioClips.push_back(projectAudioClip(clip));
    result.midiClips.reserve(track.midiClips.size());
    for (const auto& clip : track.midiClips) result.midiClips.push_back(projectMidiClip(clip));
    return result;
}

inline MixBusSpec projectMixBus(const wire::GraphMixBus& bus) {
    MixBusSpec result;
    result.id = bus.id;
    result.kind = projectMixBusKind(bus.kind);
    result.gainDb = bus.gainDb;
    result.pan = bus.pan;
    result.panLaw = panLawName(bus.panLaw);
    result.muted = bus.muted;
    result.solo = bus.solo;
    result.effects = projectEffectDevices(bus.effects);
    return result;
}

inline SendSpec projectSend(const wire::Send& send) {
    SendSpec result;
    result.id = send.id;
    result.trackId = send.trackId;
    result.returnBusId = send.returnBusId;
    result.levelDb = send.levelDb;
    result.position = projectSendPosition(send.position);
    result.enabled = send.enabled;
    return result;
}

inline SidechainSendSpec projectSidechainSend(const wire::SidechainSend& send) {
    SidechainSendSpec result;
    result.id = send.id;
    result.sourceTrackId = send.sourceTrackId;
    result.targetDeviceId = send.targetDeviceId;
    result.levelDb = send.levelDb;
    result.position = projectSendPosition(send.position);
    result.enabled = send.enabled;
    return result;
}

inline MixerSpec projectMixer(const wire::GraphMixer& mixer) {
    MixerSpec result;
    result.masterEffects = projectEffectDevices(mixer.masterEffects);
    result.buses.reserve(mixer.buses.size());
    for (const auto& bus : mixer.buses) result.buses.push_back(projectMixBus(bus));
    result.sends.reserve(mixer.sends.size());
    for (const auto& send : mixer.sends) result.sends.push_back(projectSend(send));
    result.sidechainSends.reserve(mixer.sidechainSends.size());
    for (const auto& send : mixer.sidechainSends)
        result.sidechainSends.push_back(projectSidechainSend(send));
    return result;
}

inline void projectAutomationTarget(const wire::AutomationTarget& target,
                                    AutomationTargetKind& kind, juce::String& id,
                                    juce::String& parameterId) {
    id.clear();
    parameterId.clear();
    if (const auto* track = std::get_if<wire::AutomationTarget::TrackMix>(&target.value)) {
        kind = track->parameter == wire::TrackMixParameter::volume
                   ? AutomationTargetKind::trackVolume
                   : AutomationTargetKind::trackPan;
        id = track->trackId;
    } else if (const auto* bus = std::get_if<wire::AutomationTarget::BusMix>(&target.value)) {
        kind = bus->parameter == wire::BusMixParameter::gain ? AutomationTargetKind::busGain
                                                             : AutomationTargetKind::busPan;
        id = bus->busId;
    } else if (std::holds_alternative<wire::AutomationTarget::MasterGain>(target.value)) {
        kind = AutomationTargetKind::masterGain;
    } else if (const auto* send = std::get_if<wire::AutomationTarget::SendLevel>(&target.value)) {
        kind = AutomationTargetKind::sendLevel;
        id = send->sendId;
    } else if (const auto* sidechain =
                   std::get_if<wire::AutomationTarget::SidechainSendLevel>(&target.value)) {
        kind = AutomationTargetKind::sidechainSendLevel;
        id = sidechain->sidechainSendId;
    } else if (const auto* device =
                   std::get_if<wire::AutomationTarget::DeviceParameter>(&target.value)) {
        kind = AutomationTargetKind::deviceParameter;
        id = device->deviceId;
        parameterId = device->parameterId;
    }
}

inline AutomationLaneSpec projectAutomationLane(const wire::GraphAutomationLane& lane) {
    AutomationLaneSpec result;
    projectAutomationTarget(lane.target, result.kind, result.id, result.parameterId);
    switch (lane.interpolation.kind) {
        case wire::AutomationInterpolation::Kind::linear:
            result.interpolation = AutomationInterpolationSpec::linear;
            break;
        case wire::AutomationInterpolation::Kind::step:
            result.interpolation = AutomationInterpolationSpec::step;
            break;
        case wire::AutomationInterpolation::Kind::linearAmplitude:
            result.interpolation = AutomationInterpolationSpec::linearAmplitude;
            result.transitionSeconds = lane.interpolation.durationSeconds;
            break;
    }
    result.points.reserve(lane.points.size());
    for (const auto& point : lane.points) {
        AutomationPointSpec entry;
        entry.tick = point.tick;
        entry.value = point.value;
        result.points.push_back(entry);
    }
    return result;
}

inline TimebaseSpec projectTimebase(const wire::ProjectTimebase& timebase) {
    TimebaseSpec result;
    result.tempoChanges.clear();
    result.timeSignatureChanges.clear();
    result.ppq = timebase.ppq;
    result.tempoChanges.reserve(timebase.tempoChanges.size());
    for (const auto& change : timebase.tempoChanges) {
        TempoChangeSpec entry;
        entry.tick = change.tick;
        entry.bpm = change.bpm;
        result.tempoChanges.push_back(entry);
    }
    result.timeSignatureChanges.reserve(timebase.timeSignatureChanges.size());
    for (const auto& change : timebase.timeSignatureChanges) {
        TimeSignatureChangeSpec entry;
        entry.tick = change.tick;
        entry.numerator = change.numerator;
        entry.denominator = change.denominator;
        result.timeSignatureChanges.push_back(entry);
    }
    return result;
}

inline ExecutionGraph projectExecutionGraph(const wire::ExecutionGraph& graph) {
    ExecutionGraph result;
    result.automation.reserve(graph.automation.size());
    for (const auto& lane : graph.automation)
        result.automation.push_back(projectAutomationLane(lane));
    result.timebase = projectTimebase(graph.timebase);
    result.loopRange.enabled = graph.loopRange.enabled;
    result.loopRange.startTick = graph.loopRange.startTick;
    result.loopRange.endTick = graph.loopRange.endTick;
    if (graph.punchRange.has_value()) {
        TickRangeSpec punch;
        punch.startTick = graph.punchRange->startTick;
        punch.endTick = graph.punchRange->endTick;
        result.punchRange = punch;
    }
    result.metronomeEnabled = graph.metronomeEnabled;
    result.metronomeSound = projectMetronomeSound(graph.metronomeSound);
    result.masterGainDb = graph.masterGainDb;
    result.tracks.reserve(graph.tracks.size());
    for (const auto& track : graph.tracks) result.tracks.push_back(projectTrack(track));
    result.mixer = projectMixer(graph.mixer);
    result.musicalEndTick = graph.mixdown.musicalEndTick;
    result.tailSeconds = graph.mixdown.tailSeconds;
    result.pluginWarmUpSeconds = graph.mixdown.pluginWarmUpSeconds;
    result.fadeOutSeconds = graph.mixdown.fadeOutSeconds;
    return result;
}

inline TimelineSnapshotSpec projectTimelineSnapshot(const wire::TimelineSnapshot& snapshot) {
    TimelineSnapshotSpec result;
    result.projectId = snapshot.projectId;
    result.revision = snapshot.revision;
    result.graph = projectExecutionGraph(snapshot.graph);
    return result;
}

inline RigProjectionSpec projectRigProjection(const wire::RigProjection& projection) {
    RigProjectionSpec result;
    result.rigId = projection.rigId;
    result.revision = projection.revision;
    result.audioInputChannel = projection.audioInputChannel;
    result.gainDb = projection.gainDb;
    result.effects = projectEffectDevices(projection.effects);
    return result;
}

inline OfflineCaptureTarget projectCaptureTarget(const wire::CaptureTarget& target) {
    using Target = wire::CaptureTarget;
    struct Projection final {
        OfflineCaptureTarget operator()(const Target::Track& track) const {
            return {OfflineCaptureKind::track, track.id};
        }
        OfflineCaptureTarget operator()(const Target::TrackSource& track) const {
            return {OfflineCaptureKind::trackSource, track.id};
        }
        OfflineCaptureTarget operator()(const Target::Bus& bus) const {
            return {OfflineCaptureKind::bus, bus.id};
        }
        OfflineCaptureTarget operator()(const Target::Master&) const {
            return {OfflineCaptureKind::master, {}};
        }
        OfflineCaptureTarget operator()(const Target::EffectInput& effect) const {
            return {OfflineCaptureKind::effectInput, effect.deviceId};
        }
        OfflineCaptureTarget operator()(const Target::EffectOutput& effect) const {
            return {OfflineCaptureKind::effectOutput, effect.deviceId};
        }
    };
    return std::visit(Projection{}, target.value);
}

inline OfflineRenderRequestSpec projectOfflineRenderRequest(
    const wire::OfflineRenderRequest& request) {
    OfflineRenderRequestSpec result;
    result.graph = projectExecutionGraph(request.graph);
    if (const auto* mixdown =
            std::get_if<wire::OfflineRenderOutput::Mixdown>(&request.output.value)) {
        result.destination = mixdown->destination;
    } else {
        const auto& capture = std::get<wire::OfflineRenderOutput::Capture>(request.output.value);
        result.captures.reserve(capture.outputs.size());
        for (const auto& output : capture.outputs)
            result.captures.push_back({projectCaptureTarget(output.target), output.destination});
        result.gainReductions.reserve(capture.gainReductions.size());
        for (const auto& output : capture.gainReductions)
            result.gainReductions.push_back({output.deviceId, output.destination});
    }
    result.processStartTick = request.processStartTick;
    result.startTick = request.startTick;
    result.endTick = request.endTick;
    result.sampleRate = request.sampleRate;
    result.blockSize = request.blockSize;
    result.normalize = request.normalize;
    result.tailSeconds = request.tailSeconds;
    result.includeEndEvents = request.includeEndEvents;
    result.renderMode = projectRenderMode(request.renderMode);
    return result;
}

inline bool validateTimebase(const TimebaseSpec& timebase, const juce::String& path,
                             juce::String& error) {
    if (timebase.ppq == 0) return failGraph(error, path + ".ppq", "must be positive");
    for (std::size_t index = 0; index < timebase.tempoChanges.size(); ++index) {
        const auto location = path + ".tempoChanges[" + juce::String(static_cast<int>(index)) + "]";
        const auto& change = timebase.tempoChanges[index];
        if (change.bpm <= 0.0 ||
            (index == 0 ? change.tick != 0 : change.tick <= timebase.tempoChanges[index - 1].tick))
            return failGraph(
                error, location,
                "expected positive tempo and strictly sorted changes starting at zero");
    }
    for (std::size_t index = 0; index < timebase.timeSignatureChanges.size(); ++index) {
        const auto location =
            path + ".timeSignatureChanges[" + juce::String(static_cast<int>(index)) + "]";
        const auto& change = timebase.timeSignatureChanges[index];
        const auto validDenominator = change.denominator == 1 || change.denominator == 2 ||
                                      change.denominator == 4 || change.denominator == 8 ||
                                      change.denominator == 16 || change.denominator == 32;
        if (change.numerator == 0 || !validDenominator ||
            (index == 0 ? change.tick != 0
                        : change.tick <= timebase.timeSignatureChanges[index - 1].tick))
            return failGraph(error, location,
                             "expected valid meter and strictly sorted changes starting at zero");
    }
    if (timebase.tempoChanges.empty() || timebase.timeSignatureChanges.empty())
        return failGraph(error, path, "timebase maps must not be empty");
    return true;
}

inline bool validateInstrumentMidi(const InstrumentMidiSpec& midi, const juce::String& path,
                                   juce::String& error) {
    for (std::size_t index = 0; index < midi.keyswitches.size(); ++index) {
        if (midi.keyswitches[index].note <= 127) continue;
        const auto itemPath = path + ".keyswitches[" + juce::String(static_cast<int>(index)) + "]";
        return failGraph(error, itemPath + ".note", "must be in 0..=127");
    }
    return true;
}

inline bool validateEffectDevice(const EffectDeviceSpec& device, const juce::String& path,
                                 juce::String& error) {
    const auto& id = effectDeviceId(device);
    if (id.isEmpty()) return failGraph(error, path, "requires a non-empty id");
    if (const auto* plugin = std::get_if<Vst3EffectSpec>(&device)) {
        if (plugin->path.isEmpty()) return failGraph(error, path + ".path", "must not be empty");
    }
    return true;
}

inline bool validateAudioClip(const AudioClipSpec& clip, const juce::String& path,
                              juce::String& error) {
    if (clip.sourceSampleRate == 0)
        return failGraph(error, path + ".sourceSampleRate", "must be greater than 0");
    if (clip.durationSampleRate == 0)
        return failGraph(error, path + ".durationSampleRate", "must be greater than 0");
    if (clip.sourceEndFrame <= clip.sourceStartFrame)
        return failGraph(error, path + ".sourceEndFrame", "must be greater than sourceStartFrame");
    if (clip.durationFrames == 0)
        return failGraph(error, path + ".durationFrames", "must be greater than 0");
    if (!std::isfinite(static_cast<float>(std::pow(10.0, clip.gainDb / 20.0))))
        return failGraph(error, path + ".gainDb", "exceeds the audio engine range");
    if (clip.pan < -1.0 || clip.pan > 1.0)
        return failGraph(error, path + ".pan", "must be between -1 and 1");
    return true;
}

inline bool validateMidiNote(const MidiNoteSpec& note, const juce::String& path,
                             juce::String& error) {
    if (note.durationTicks == 0)
        return failGraph(error, path + ".durationTicks", "must be greater than 0");
    if (note.note > 127) return failGraph(error, path + ".note", "must be in 0..=127");
    if (note.velocity == 0 || note.velocity > 127)
        return failGraph(error, path + ".velocity", "must be in 1..=127");
    if (note.channel < 1 || note.channel > 16)
        return failGraph(error, path + ".channel", "must be in 1..=16");
    return true;
}

inline bool validateMidiEvent(const MidiEventSpec& event, const juce::String& path,
                              juce::String& error) {
    if (event.channel < 1 || event.channel > 16)
        return failGraph(error, path + ".channel", "must be in 1..=16");
    if (event.data1 > 127) return failGraph(error, path + ".data1", "must be in 0..=127");
    if (event.data2 > 127) return failGraph(error, path + ".data2", "must be in 0..=127");
    return true;
}

inline bool validateInstrumentControlEvent(const InstrumentControlEventSpec& control,
                                           const juce::String& path, juce::String& error) {
    if (control.type == "sustainPedal") return true;
    if (control.type == "parameterRamp") {
        if (control.parameter.isEmpty() || control.durationTicks == 0 ||
            !std::isfinite(control.value) || !std::isfinite(control.endValue))
            return failGraph(error, path, "invalid parameter ramp");
        return true;
    }
    if (control.type == "keySwitch") {
        if (control.note > 127) return failGraph(error, path + ".note", "must be in 0..=127");
        if (control.latch && !control.down)
            return failGraph(error, path + ".down", "latch selection must press the key");
        return true;
    }
    if (control.type == "controlChange") {
        if (control.controllerNumber > 127)
            return failGraph(error, path + ".number", "must be in 0..=127");
        if (control.controllerValue > 127)
            return failGraph(error, path + ".value", "must be in 0..=127");
        return true;
    }
    if (control.type == "parameterChange") {
        if (control.parameter.isEmpty())
            return failGraph(error, path + ".parameter", "must not be empty");
        if (!std::isfinite(control.value))
            return failGraph(error, path, "value cannot be represented as f32");
        return true;
    }
    if (control.type == "pitchBend") {
        if (control.value < -1.0f || control.value > 1.0f)
            return failGraph(error, path, "control value is out of range");
        return true;
    }
    if (control.type == "modWheel" || control.type == "aftertouch") {
        if (control.value < 0.0f || control.value > 1.0f)
            return failGraph(error, path, "control value is out of range");
        return true;
    }
    return failGraph(error, path, "unknown instrument control type");
}

inline bool validateMidiClip(const MidiClipSpec& clip, const juce::String& path,
                             juce::String& error) {
    if (clip.durationTicks == 0)
        return failGraph(error, path + ".durationTicks", "must be greater than 0");
    for (std::size_t index = 0; index < clip.notes.size(); ++index) {
        const auto notePath = path + ".notes[" + juce::String(static_cast<int>(index)) + "]";
        if (!validateMidiNote(clip.notes[index], notePath, error)) return false;
        if (clip.notes[index].startTick >= clip.durationTicks)
            return failGraph(error, notePath + ".startTick",
                             "must be less than clip durationTicks");
    }
    for (std::size_t index = 0; index < clip.instrumentControlEvents.size(); ++index) {
        const auto eventPath =
            path + ".instrumentControlEvents[" + juce::String(static_cast<int>(index)) + "]";
        const auto& control = clip.instrumentControlEvents[index];
        if (!validateInstrumentControlEvent(control, eventPath, error)) return false;
        if (control.tick > clip.durationTicks)
            return failGraph(error, eventPath + ".tick", "exceeds clip durationTicks");
        if (control.type == "keySwitch" && control.tick == clip.durationTicks &&
            (control.latch || control.down))
            return failGraph(error, eventPath + ".tick",
                             "key switch press requires a following tick");
        if (control.type == "parameterRamp" &&
            control.durationTicks > clip.durationTicks - control.tick)
            return failGraph(error, eventPath + ".durationTicks",
                             "ramp exceeds clip durationTicks");
    }
    for (std::size_t index = 0; index < clip.events.size(); ++index) {
        const auto eventPath = path + ".events[" + juce::String(static_cast<int>(index)) + "]";
        if (!validateMidiEvent(clip.events[index], eventPath, error)) return false;
        if (clip.events[index].tick >= clip.durationTicks)
            return failGraph(error, eventPath + ".tick", "must be less than clip durationTicks");
    }
    return true;
}

inline bool validateAutomationLane(const AutomationLaneSpec& lane, const juce::String& path,
                                   juce::String& error) {
    const auto targetPath = path + ".target";
    if (lane.kind != AutomationTargetKind::masterGain && lane.id.isEmpty())
        return failGraph(error, targetPath, "target ID must be non-empty");
    if (lane.kind == AutomationTargetKind::deviceParameter && lane.parameterId.isEmpty())
        return failGraph(error, targetPath, "parameter ID must be non-empty");
    if (lane.interpolation == AutomationInterpolationSpec::linearAmplitude &&
        (lane.transitionSeconds <= 0.0 || lane.kind != AutomationTargetKind::trackVolume))
        return failGraph(error, path, "invalid amplitude transition");
    if (lane.points.empty() || lane.points.size() > 16384)
        return failGraph(error, path + ".points", "requires 1..16384 points");
    const auto pan =
        lane.kind == AutomationTargetKind::trackPan || lane.kind == AutomationTargetKind::busPan;
    const auto device = lane.kind == AutomationTargetKind::deviceParameter;
    const auto volume = lane.kind == AutomationTargetKind::trackVolume;
    const auto minimum = pan      ? -1.0
                         : device ? 0.0
                         : volume ? -std::numeric_limits<double>::max()
                                  : -90.0;
    const auto maximum = pan || device                                   ? 1.0
                         : lane.kind == AutomationTargetKind::masterGain ? 0.0
                         : volume ? 20.0 * std::log10(std::numeric_limits<float>::max())
                                  : 24.0;
    for (std::size_t index = 0; index < lane.points.size(); ++index) {
        const auto pointPath = path + ".points[" + juce::String(static_cast<int>(index)) + "]";
        const auto& point = lane.points[index];
        if (point.value < minimum || point.value > maximum)
            return failGraph(error, pointPath + ".value", "outside target value range");
        if (index > 0 && point.tick <= lane.points[index - 1].tick)
            return failGraph(error, pointPath + ".tick", "ticks must be strictly increasing");
    }
    return true;
}

inline bool validateMixerGraph(const ExecutionGraph& graph, const juce::String& graphPath,
                               juce::String& error) {
    std::set<juce::String> channelIds, deviceIds, effectDeviceIds, instrumentIds, sendIds;
    std::set<std::pair<juce::String, juce::String>> routes;
    const auto effectsValid = [&](const std::vector<EffectDeviceSpec>& effects) {
        for (const auto& effect : effects) {
            const auto& id = effectDeviceId(effect);
            if (id.isEmpty() || !deviceIds.insert(id).second || !effectDeviceIds.insert(id).second)
                return false;
        }
        return true;
    };
    const auto tracksPath = graphPath + ".tracks";
    for (std::size_t index = 0; index < graph.tracks.size(); ++index) {
        const auto& track = graph.tracks[index];
        const auto trackPath = tracksPath + "[" + juce::String(static_cast<int>(index)) + "]";
        if (track.id.isEmpty() || !channelIds.insert(track.id).second ||
            !effectsValid(track.effects)) {
            error = "graph channel and device identities must be unique";
            return false;
        }
        for (std::size_t effectIndex = 0; effectIndex < track.effects.size(); ++effectIndex) {
            if (!validateEffectDevice(track.effects[effectIndex],
                                      trackPath + ".effects[" + juce::String(effectIndex) + "]",
                                      error))
                return false;
        }
        if (track.instrument) {
            const auto& instrumentId =
                std::visit([](const auto& instrument) { return instrument.id; }, *track.instrument);
            if (!deviceIds.insert(instrumentId).second ||
                !instrumentIds.insert(instrumentId).second) {
                error = "graph channel and device identities must be unique";
                return false;
            }
        }
    }
    const auto busesPath = graphPath + ".mixer.buses";
    for (std::size_t index = 0; index < graph.mixer.buses.size(); ++index) {
        const auto& bus = graph.mixer.buses[index];
        const auto busPath = busesPath + "[" + juce::String(static_cast<int>(index)) + "]";
        if (bus.id.isEmpty() || !channelIds.insert(bus.id).second || !effectsValid(bus.effects)) {
            error = "graph channel and device identities must be unique";
            return false;
        }
        for (std::size_t effectIndex = 0; effectIndex < bus.effects.size(); ++effectIndex) {
            if (!validateEffectDevice(bus.effects[effectIndex],
                                      busPath + ".effects[" + juce::String(effectIndex) + "]",
                                      error))
                return false;
        }
    }
    if (!effectsValid(graph.mixer.masterEffects)) {
        error = "graph device identities must be unique";
        return false;
    }
    const auto hasBus = [&](const juce::String& id, const MixBusKindSpec kind) {
        return std::any_of(graph.mixer.buses.begin(), graph.mixer.buses.end(),
                           [&](const auto& bus) { return bus.id == id && bus.kind == kind; });
    };
    for (const auto& track : graph.tracks) {
        if (track.outputBusId && !hasBus(*track.outputBusId, MixBusKindSpec::group)) {
            error = "track output group is unavailable: " + *track.outputBusId;
            return false;
        }
    }
    for (const auto& send : graph.mixer.sends) {
        if (send.id.isEmpty() || !sendIds.insert(send.id).second ||
            !routes.emplace(send.trackId, send.returnBusId).second ||
            !std::any_of(graph.tracks.begin(), graph.tracks.end(),
                         [&](const auto& track) { return track.id == send.trackId; }) ||
            !hasBus(send.returnBusId, MixBusKindSpec::returnBus)) {
            error = "send routing cannot be executed: " + send.id;
            return false;
        }
    }
    std::set<juce::String> sidechainIds;
    std::set<std::pair<juce::String, juce::String>> sidechainRoutes;
    for (const auto& send : graph.mixer.sidechainSends) {
        if (send.id.isEmpty() || !sidechainIds.insert(send.id).second ||
            channelIds.contains(send.id) || sendIds.contains(send.id) ||
            !sidechainRoutes.emplace(send.sourceTrackId, send.targetDeviceId).second) {
            error = "sidechain routing cannot be executed: " + send.id;
            return false;
        }
        const auto source =
            std::find_if(graph.tracks.begin(), graph.tracks.end(),
                         [&](const auto& track) { return track.id == send.sourceTrackId; });
        if (source == graph.tracks.end()) {
            error = "sidechain routing cannot be executed: " + send.id;
            return false;
        }
        const auto isTrackEffect = [&](const juce::String& deviceId) {
            return std::any_of(
                source->effects.begin(), source->effects.end(),
                [&](const auto& effect) { return effectDeviceId(effect) == deviceId; });
        };
        if (instrumentIds.contains(send.targetDeviceId) ||
            !effectDeviceIds.contains(send.targetDeviceId) || isTrackEffect(send.targetDeviceId)) {
            error = "sidechain routing cannot be executed: " + send.id;
            return false;
        }
    }
    if (graph.automation.size() > 16'384) {
        error = "graph cannot contain more than 16384 automation lanes";
        return false;
    }
    std::set<std::tuple<AutomationTargetKind, juce::String, juce::String>> targets;
    for (const auto& lane : graph.automation) {
        bool resolved = true;
        switch (lane.kind) {
            case AutomationTargetKind::trackVolume:
            case AutomationTargetKind::trackPan:
                resolved = std::any_of(graph.tracks.begin(), graph.tracks.end(),
                                       [&](const auto& track) { return track.id == lane.id; });
                break;
            case AutomationTargetKind::busGain:
            case AutomationTargetKind::busPan:
                resolved = std::any_of(graph.mixer.buses.begin(), graph.mixer.buses.end(),
                                       [&](const auto& bus) { return bus.id == lane.id; });
                break;
            case AutomationTargetKind::sendLevel:
                resolved = sendIds.contains(lane.id);
                break;
            case AutomationTargetKind::sidechainSendLevel:
                resolved = sidechainIds.contains(lane.id);
                break;
            case AutomationTargetKind::deviceParameter:
                break;
            case AutomationTargetKind::masterGain:
                break;
        }
        if (!resolved || !targets.emplace(lane.kind, lane.id, lane.parameterId).second) {
            error = "automation target is missing or duplicated: " + lane.id;
            return false;
        }
    }
    return true;
}

inline bool validateExecutionGraph(const ExecutionGraph& graph, const juce::String& graphPath,
                                   juce::String& error) {
    if (!validateTimebase(graph.timebase, graphPath + ".timebase", error)) return false;
    if (graph.loopRange.enabled && graph.loopRange.endTick <= graph.loopRange.startTick)
        return failGraph(error, graphPath + ".loopRange.endTick",
                         "must be greater than startTick when enabled");
    if (graph.punchRange.has_value() && graph.punchRange->endTick <= graph.punchRange->startTick)
        return failGraph(error, graphPath + ".punchRange.endTick",
                         "must be greater than startTick");
    if (graph.tailSeconds < 0.0 || graph.fadeOutSeconds < 0.0)
        return failGraph(error, graphPath + ".mixdown", "durations must be nonnegative");
    if (graph.pluginWarmUpSeconds < 0.0 || graph.pluginWarmUpSeconds > 60.0)
        return failGraph(error, graphPath + ".mixdown.pluginWarmUpSeconds",
                         "must be between 0 and 60");
    if (graph.masterGainDb < -90.0 || graph.masterGainDb > 0.0)
        return failGraph(error, graphPath + ".masterGainDb", "must be between -90 and 0");
    for (std::size_t index = 0; index < graph.tracks.size(); ++index) {
        const auto trackPath = graphPath + ".tracks[" + juce::String(static_cast<int>(index)) + "]";
        const auto& track = graph.tracks[index];
        std::set<juce::String> sources;
        for (const auto& source : track.externalAudioSourceTrackIds) {
            if (source.isEmpty() || !sources.insert(source).second)
                return failGraph(error, trackPath + ".externalAudioSourceTrackIds",
                                 "requires unique track ids");
        }
        if (track.panLaw != "equalPower" && track.panLaw != "unityCenterStereo" &&
            track.panLaw != "linearBalance")
            return failGraph(error, trackPath + ".panLaw", "unknown pan law");
        if (!std::isfinite(static_cast<float>(std::pow(10.0, track.gainDb / 20.0))))
            return failGraph(error, trackPath + ".gainDb", "exceeds the audio engine range");
        if (track.pan < -1.0 || track.pan > 1.0)
            return failGraph(error, trackPath + ".pan", "must be between -1 and 1");
        if (track.audioInput.has_value() && track.audioInput->channelIndex >= 32)
            return failGraph(error, trackPath + ".audioInput.channelIndex", "must be less than 32");
        if (track.midiInput.channel.has_value() &&
            (*track.midiInput.channel < 1 || *track.midiInput.channel > 16))
            return failGraph(error, trackPath + ".midiInput.channel", "must be in 1..=16");
        for (std::size_t effectIndex = 0; effectIndex < track.effects.size(); ++effectIndex) {
            if (!validateEffectDevice(track.effects[effectIndex],
                                      trackPath + ".effects[" + juce::String(effectIndex) + "]",
                                      error))
                return false;
        }
        if (track.instrument.has_value()) {
            const auto instrumentPath = trackPath + ".instrument";
            const auto& midi = std::visit(
                [](const auto& instrument) -> const InstrumentMidiSpec& { return instrument.midi; },
                *track.instrument);
            if (!validateInstrumentMidi(midi, instrumentPath + ".midi", error)) return false;
        }
        for (std::size_t clipIndex = 0; clipIndex < track.audioClips.size(); ++clipIndex) {
            if (!validateAudioClip(track.audioClips[clipIndex],
                                   trackPath + ".audioClips[" + juce::String(clipIndex) + "]",
                                   error))
                return false;
        }
        for (std::size_t clipIndex = 0; clipIndex < track.midiClips.size(); ++clipIndex) {
            if (!validateMidiClip(track.midiClips[clipIndex],
                                  trackPath + ".midiClips[" + juce::String(clipIndex) + "]", error))
                return false;
        }
    }
    const auto mixerPath = graphPath + ".mixer";
    for (std::size_t index = 0; index < graph.mixer.buses.size(); ++index) {
        const auto busPath = mixerPath + ".buses[" + juce::String(static_cast<int>(index)) + "]";
        const auto& bus = graph.mixer.buses[index];
        if (!std::isfinite(static_cast<float>(std::pow(10.0, bus.gainDb / 20.0))) ||
            bus.pan < -1.0 || bus.pan > 1.0)
            return failGraph(error, busPath, "mix controls are outside their ranges");
        if (bus.panLaw != "equalPower" && bus.panLaw != "unityCenterStereo" &&
            bus.panLaw != "linearBalance")
            return failGraph(error, busPath + ".panLaw", "unknown pan law");
        for (std::size_t effectIndex = 0; effectIndex < bus.effects.size(); ++effectIndex) {
            if (!validateEffectDevice(bus.effects[effectIndex],
                                      busPath + ".effects[" + juce::String(effectIndex) + "]",
                                      error))
                return false;
        }
    }
    for (std::size_t index = 0; index < graph.mixer.masterEffects.size(); ++index) {
        if (!validateEffectDevice(
                graph.mixer.masterEffects[index],
                mixerPath + ".masterEffects[" + juce::String(static_cast<int>(index)) + "]", error))
            return false;
    }
    for (std::size_t index = 0; index < graph.mixer.sends.size(); ++index) {
        const auto location = mixerPath + ".sends[" + juce::String(static_cast<int>(index)) + "]";
        const auto& send = graph.mixer.sends[index];
        if (send.levelDb < -90.0 || send.levelDb > 24.0)
            return failGraph(error, location + ".levelDb", "must be between -90 and 24");
    }
    for (std::size_t index = 0; index < graph.mixer.sidechainSends.size(); ++index) {
        const auto location =
            mixerPath + ".sidechainSends[" + juce::String(static_cast<int>(index)) + "]";
        const auto& send = graph.mixer.sidechainSends[index];
        if (send.levelDb < -90.0 || send.levelDb > 24.0)
            return failGraph(error, location + ".levelDb", "must be between -90 and 24");
    }
    for (std::size_t index = 0; index < graph.automation.size(); ++index) {
        if (!validateAutomationLane(
                graph.automation[index],
                graphPath + ".automation[" + juce::String(static_cast<int>(index)) + "]", error))
            return false;
    }
    return validateMixerGraph(graph, graphPath, error);
}

inline bool validateRigProjection(const RigProjectionSpec& projection, juce::String& error) {
    if (projection.rigId.isEmpty())
        return failGraph(error, "projection.rigId", "must not be empty");
    if (!std::isfinite(projection.gainDb))
        return failGraph(error, "projection.gainDb", "must be finite");
    if (projection.effects.size() > 256)
        return failGraph(error, "projection.effects", "contains too many effects");
    std::set<juce::String> deviceIds;
    for (std::size_t index = 0; index < projection.effects.size(); ++index) {
        const auto path = "projection.effects[" + juce::String(static_cast<int>(index)) + "]";
        const auto& device = projection.effects[index];
        if (!validateEffectDevice(device, path, error)) return false;
        if (!deviceIds.insert(effectDeviceId(device)).second)
            return failGraph(error, path + ".id", "must be unique inside the rig");
    }
    return true;
}

inline bool validateOfflineRenderRequest(const OfflineRenderRequestSpec& request,
                                         juce::String& error) {
    if (!validateExecutionGraph(request.graph, "request.graph", error)) return false;
    if (request.destination.isEmpty() == request.captures.empty())
        return failGraph(error, "request.output", "invalid render output");
    if (!request.captures.empty()) {
        if (request.normalize)
            return failGraph(error, "request.normalize", "capture cannot be normalized");
        std::set<std::pair<OfflineCaptureKind, juce::String>> targets;
        std::set<juce::String> paths;
        for (std::size_t index = 0; index < request.captures.size(); ++index) {
            const auto path =
                "request.output.outputs[" + juce::String(static_cast<int>(index)) + "]";
            const auto& capture = request.captures[index];
            if (capture.target.kind != OfflineCaptureKind::master &&
                capture.target.id.trim().isEmpty())
                return failGraph(error, path + ".target.id", "must not be empty");
            if (capture.destination.trim().isEmpty() || !paths.insert(capture.destination).second ||
                !targets.emplace(capture.target.kind, capture.target.id).second)
                return failGraph(error, path,
                                 "targets and destinations must be nonempty and unique");
        }
        std::set<juce::String> deviceIds;
        for (std::size_t index = 0; index < request.gainReductions.size(); ++index) {
            const auto& reduction = request.gainReductions[index];
            if (reduction.deviceId.trim().isEmpty() || reduction.destination.trim().isEmpty() ||
                !deviceIds.insert(reduction.deviceId).second ||
                !paths.insert(reduction.destination).second)
                return failGraph(
                    error,
                    "request.output.gainReductions[" + juce::String(static_cast<int>(index)) + "]",
                    "devices and destinations must be nonempty and unique");
        }
    }
    if (request.tailSeconds < 0.0)
        return failGraph(error, "request.tailSeconds", "must be nonnegative");
    if (request.processStartTick > request.startTick)
        return failGraph(error, "request.processStartTick", "must not be after startTick");
    if (request.endTick <= request.startTick)
        return failGraph(error, "request.endTick", "must be greater than startTick");
    if (request.sampleRate == 0)
        return failGraph(error, "request.sampleRate", "must be greater than 0");
    if (request.blockSize == 0)
        return failGraph(error, "request.blockSize", "must be greater than 0");
    if (request.blockSize > static_cast<std::uint32_t>(std::numeric_limits<int>::max()))
        return failGraph(error, "request.blockSize", "exceeds the native block size range");
    return true;
}

}  // namespace contract_detail

[[nodiscard]] inline bool decodeTimelineSnapshot(const juce::var& value,
                                                 TimelineSnapshotSpec& output,
                                                 juce::String& error) {
    wire::TimelineSnapshot decoded;
    if (!wire::decodeTimelineSnapshot(value, "snapshot", decoded, error)) return false;
    output = contract_detail::projectTimelineSnapshot(decoded);
    return contract_detail::validateExecutionGraph(output.graph, "snapshot.graph", error);
}

[[nodiscard]] inline bool decodeOfflineRenderRequest(const juce::var& value,
                                                     OfflineRenderRequestSpec& output,
                                                     juce::String& error) {
    wire::OfflineRenderRequest decoded;
    if (!wire::decodeOfflineRenderRequest(value, "request", decoded, error)) return false;
    output = contract_detail::projectOfflineRenderRequest(decoded);
    return contract_detail::validateOfflineRenderRequest(output, error);
}

[[nodiscard]] inline bool decodePluginState(const juce::var& value, PluginStateSpec& output,
                                            juce::String& error) {
    wire::GraphPluginState decoded;
    if (!wire::decodeGraphPluginState(value, "pluginState", decoded, error)) return false;
    output = contract_detail::projectPluginState(decoded);
    return true;
}

[[nodiscard]] inline bool decodeRigProjection(const juce::var& value, RigProjectionSpec& output,
                                              juce::String& error) {
    wire::RigProjection decoded;
    if (!wire::decodeRigProjection(value, "projection", decoded, error)) return false;
    output = contract_detail::projectRigProjection(decoded);
    return contract_detail::validateRigProjection(output, error);
}

}  // namespace riffra
