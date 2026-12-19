#include <JuceHeader.h>

#include <array>
#include <cmath>
#include <iostream>
#include <utility>

#include "contract/ExecutionGraph.h"
#include "instruments/Vst3InstrumentRuntime.h"
#include "timeline/TimelineEngine.h"

namespace {

riffra::TimelineSnapshotSpec makeSnapshot(const juce::String& effectPath,
                                          const juce::String& instrumentPath) {
    riffra::TimelineSnapshotSpec snapshot;
    snapshot.projectId = "real-vst-runtime-test";
    snapshot.revision = 1;
    snapshot.graph.timebase = {960, {{0, 120.0}}, {{0, 4, 4}}};

    riffra::TrackSpec instrumentTrack;
    instrumentTrack.id = "track:instrument";
    instrumentTrack.kind = riffra::TrackKindSpec::instrument;
    instrumentTrack.armed = true;
    instrumentTrack.effects.push_back(
        riffra::Vst3EffectSpec{"device:instrument-effect", effectPath, {}});
    instrumentTrack.instrument =
        riffra::Vst3InstrumentSpec{"device:instrument", instrumentPath, {}, {}};
    snapshot.graph.tracks.push_back(std::move(instrumentTrack));

    riffra::TrackSpec audioTrack;
    audioTrack.id = "track:audio";
    audioTrack.kind = riffra::TrackKindSpec::audio;
    audioTrack.armed = true;
    audioTrack.monitorInput = true;
    audioTrack.effects.push_back(riffra::Vst3EffectSpec{"device:audio-effect", effectPath, {}});
    snapshot.graph.tracks.push_back(std::move(audioTrack));
    return snapshot;
}

riffra::Vst3EffectSpec& audioEffect(riffra::TimelineSnapshotSpec& snapshot) {
    for (auto& track : snapshot.graph.tracks)
        if (track.id == "track:audio")
            return std::get<riffra::Vst3EffectSpec>(track.effects.front());
    std::abort();
}

}  // namespace

int main(int argc, char** argv) {
    if (argc != 3) {
        std::cerr << "expected effect and instrument VST3 paths\n";
        return 2;
    }

    juce::ScopedJuceInitialiser_GUI juceInitialiser;
    {
        juce::String error;
        const auto instrument = riffra::Vst3InstrumentRuntime::create(
            argv[2], "device:instrument", 44'100.0, 64, riffra::PluginProcessingMode::realtime, {},
            {}, error);
        if (!instrument) {
            std::cerr << "realtime instrument did not load: " << error << '\n';
            return 1;
        }
        if (instrument->vst3Rack()->status().processedBlocks != 0) {
            std::cerr << "instrument processed audio before warm-up\n";
            return 1;
        }
        instrument->warmUp(44'100.0, 64);
        if (instrument->vst3Rack()->status().processedBlocks != 8) {
            std::cerr << "realtime instrument warm-up processed unexpected block count\n";
            return 1;
        }
    }
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    riffra::TimelineEngine engine(true);
    juce::String error;
    auto snapshot = makeSnapshot(argv[1], argv[2]);

    if (engine.loadSnapshot(snapshot, formats, 48'000.0, 512, error, false) !=
        riffra::SnapshotLoadResult::prepared) {
        std::cerr << error << '\n';
        return 1;
    }
    if (engine.commitPreparedSnapshot(error) != riffra::RealtimeRequest::accepted) {
        std::cerr << error << '\n';
        return 1;
    }
    const riffra::EffectOwnerSpec owner{riffra::EffectOwnerKindSpec::track, "track:audio"};
    const auto parameters = engine.deviceParameterStatus(owner, "device:audio-effect", error);
    if (!parameters || parameters->parameters.size() < 4) {
        std::cerr << "test effect parameters missing: " << error << '\n';
        return 1;
    }
    const auto& level = parameters->parameters[1];
    const auto& mode = parameters->parameters[2];
    if (level.label != "dB" || level.displayValue.isEmpty() || level.discrete ||
        level.stepCount != 0 || !mode.discrete || mode.stepCount != 3 || mode.choices.size() != 3 ||
        mode.choices[1].displayValue != "Warm" || mode.choices[1].value != 0.5f ||
        parameters->parameters[0].defaultValue != 0.5f ||
        parameters->parameters[3].choices[0].displayValue != "Small") {
        std::cerr << "test effect metadata mismatch\n";
        return 1;
    }
    const auto processRack = [&] {
        auto rack = engine.deviceHandle(owner, "device:audio-effect");
        if (rack == nullptr) return;
        std::array<float, 512> left{};
        std::array<float, 512> right{};
        const std::array<float*, 2> outputs{left.data(), right.data()};
        rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, 512);
    };

    auto updated = snapshot;
    updated.revision = 2;
    audioEffect(updated).state.parameterValues = {0.25f};
    if (engine.loadSnapshot(updated, formats, 48'000.0, 512, error) !=
        riffra::SnapshotLoadResult::prepared) {
        std::cerr << error << '\n';
        return 1;
    }
    processRack();
    const auto changed = engine.deviceParameterStatus(owner, "device:audio-effect", error);
    if (!changed || changed->parameters[0].value != 0.25f) return 1;

    auto modeChangedSnapshot = snapshot;
    modeChangedSnapshot.revision = 3;
    const auto rack = engine.deviceHandle(owner, "device:audio-effect");
    if (rack == nullptr) return 1;
    auto values = rack->readParameterValues();
    if (values.size() < 3) return 1;
    values[0] = 0.25f;
    values[2] = 0.5f;
    audioEffect(modeChangedSnapshot).state.parameterValues = values;
    if (engine.loadSnapshot(modeChangedSnapshot, formats, 48'000.0, 512, error) !=
        riffra::SnapshotLoadResult::prepared) {
        std::cerr << error << '\n';
        return 1;
    }
    processRack();
    const auto modeChanged = engine.deviceParameterStatus(owner, "device:audio-effect", error);
    if (!modeChanged || modeChanged->parameters[2].displayValue != "Warm" ||
        modeChanged->parameters[3].displayValue != "Short" ||
        modeChanged->parameters[3].choices[2].displayValue != "Long") {
        std::cerr << "mode-dependent parameter metadata did not update: " << error << '\n';
        return 1;
    }
    const auto modeParameterId = modeChanged->parameters[2].parameterId;
    if (!modeParameterId) {
        std::cerr << "mode parameter ID is missing\n";
        return 1;
    }
    const auto converted = engine.deviceParameterValueForText(
        owner, "device:audio-effect", *modeParameterId, "Warm", false, error);
    if (!converted || converted->parameters.size() != 1u ||
        std::abs(converted->parameters[0].value - 0.5f) > 0.0001f) {
        std::cerr << "display conversion failed: " << error << '\n';
        return 1;
    }
    for (const auto* invalid : {"unknown", "250 Hz"}) {
        error.clear();
        if (engine.deviceParameterValueForText(owner, "device:audio-effect", *modeParameterId,
                                               invalid, false, error) ||
            engine.deviceParameterStatus(owner, "device:audio-effect", error)
                    ->parameters[2]
                    .value != 0.5f) {
            std::cerr << "invalid display text changed plugin state\n";
            return 1;
        }
    }
    if (!engine.previewDeviceParameter(owner, "device:audio-effect", 2, 0.0f, error)) {
        std::cerr << error << '\n';
        return 1;
    }
    processRack();
    const auto previewed = engine.deviceParameterStatus(owner, "device:audio-effect", error);
    if (!previewed || previewed->parameters[2].displayValue != "Clean" ||
        previewed->parameters[3].displayValue != "Small" ||
        previewed->parameters[3].choices[2].displayValue != "Large") {
        std::cerr << "preview parameter metadata did not update: " << error << '\n';
        return 1;
    }
    const auto captured = engine.devicePersistedState(owner, "device:audio-effect", error);
    if (!captured || captured->editToken != 0) {
        std::cerr << "plugin state capture failed: " << error << '\n';
        return 1;
    }
    return 0;
}
