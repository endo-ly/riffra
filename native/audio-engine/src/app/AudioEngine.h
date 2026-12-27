#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <cstdint>
#include <memory>
#include <optional>
#include <thread>

#include "AudioCommandDispatcher.h"
#include "OutputTapPublisher.h"
#include "RuntimeLifecycleExecutor.h"
#include "device/AudioDeviceController.h"
#include "device/MidiInputService.h"
#include "device/OutputTap.h"
#include "pipeline/AudioRenderPipeline.h"
#include "protocol/AudioProtocol.h"
#include "timeline/TimelineEngine.h"

namespace riffra {

/// Owns the --serve runtime and coordinates its existing thread boundaries.
class AudioEngine final {
public:
    AudioEngine();
    ~AudioEngine();

    AudioEngine(const AudioEngine&) = delete;
    AudioEngine& operator=(const AudioEngine&) = delete;

    [[nodiscard]] int serve(std::optional<std::uint32_t> parentPid,
                            const AudioConfiguration& startupConfiguration,
                            const juce::String& crashBreadcrumbPath,
                            const juce::String& stateDirectory);
    /// Writes one protocol event through the engine's ordered output.
    void reportEvent(const SidecarEventSpec& event);

private:
    void stopRecording();

    ProtocolOutput protocolOutput;
    juce::AudioFormatManager formatManager;
    TimelineEngine timelineEngine;
    AudioRenderPipeline pipeline;
    OutputTap outputTap;
    OutputTapPublisher outputTapPublisher;
    AudioDeviceController deviceController;
    MidiInputService midiInputs;
    RuntimeLifecycleExecutor runtimeLifecycle;
    std::unique_ptr<AudioCommandDispatcher> commandDispatcher;
    std::atomic<bool> watchdogRunning{false};
    std::atomic<bool> midiPollRunning{false};
    std::atomic<bool> telemetryPushRunning{false};
    std::thread watchdog;
    std::thread midiPollThread;
    std::thread telemetryPushThread;
};

}  // namespace riffra
