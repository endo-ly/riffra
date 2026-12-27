#include "AudioProtocol.h"

#include <atomic>
#include <condition_variable>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <utility>

#include "OutputQueue.h"
#include "ProtocolChannel.h"

namespace riffra {
namespace {

/// RIFFRA_FAULT_MODE=stdoutFlood writes one oversized line to the protocol
/// channel before the first control output of the process.
void stdoutFlood() {
    if (juce::SystemStats::getEnvironmentVariable("RIFFRA_FAULT_MODE", {}) != "stdoutFlood") return;
    static std::atomic<bool> emitted{false};
    if (emitted.exchange(true, std::memory_order_acq_rel)) return;
    writeProtocolLine(std::string(256 * 1024, 'x'));
}

enum class OutputKind { control, telemetry };

class OutputWriter final {
public:
    OutputWriter() = default;

    ~OutputWriter() { stop(); }

    void enqueue(std::string line, const OutputKind kind) {
        if (kind == OutputKind::control) stdoutFlood();
        {
            const std::lock_guard lock(mutex);
            if (stopped) return;
            ensureStarted();
            if (kind == OutputKind::control) {
                // A control message is an ordering barrier for lossy telemetry. Any telemetry
                // still queued here describes an earlier state and must not overtake it.
                outputQueue.enqueueControl(std::move(line));
            } else {
                outputQueue.enqueueTelemetry(std::move(line));
            }
        }
        wake.notify_one();
    }

    void enqueueOutputBlock(std::string line) {
        {
            const std::lock_guard lock(mutex);
            if (stopped) return;
            ensureStarted();
            outputQueue.enqueueOutputBlock(std::move(line));
        }
        wake.notify_one();
    }

    void enqueueState(std::string key, std::string line) {
        {
            const std::lock_guard lock(mutex);
            if (stopped) return;
            ensureStarted();
            outputQueue.enqueueState(std::move(key), std::move(line));
        }
        wake.notify_one();
    }

    void enqueueClosingState(std::string line) {
        {
            const std::lock_guard lock(mutex);
            if (stopped) return;
            ensureStarted();
            outputQueue.enqueueClosingState(std::move(line));
        }
        wake.notify_one();
    }

    void stop() {
        {
            const std::lock_guard lock(mutex);
            stopped = true;
            outputQueue.discardStates();
        }
        wake.notify_one();
        if (writer.joinable()) writer.join();
    }

private:
    void ensureStarted() {
        if (writer.joinable()) return;
        writer = std::thread([this] { run(); });
    }

    void run() {
        for (;;) {
            std::string line;
            {
                std::unique_lock lock(mutex);
                wake.wait(lock, [this] { return stopped || !outputQueue.empty(); });
                if (stopped && outputQueue.empty()) return;
                if (outputQueue.hasControl()) {
                    line = outputQueue.takeControl();
                } else if (outputQueue.hasOutputBlock()) {
                    line = outputQueue.takeOutputBlock();
                } else {
                    line = outputQueue.takeTelemetry();
                }
            }
            writeProtocolLine(line);
        }
    }

    std::mutex mutex;
    std::condition_variable wake;
    OutputQueue outputQueue;
    std::thread writer;
    bool stopped = false;
};

std::string line(const juce::var& value) { return juce::JSON::toString(value, true).toStdString(); }

std::string deviceKey(const juce::String& projectId, const juce::String& deviceId) {
    return (projectId + ":" + deviceId).toStdString();
}

}  // namespace

class ProtocolOutput::Impl final {
public:
    OutputWriter writer;
    juce::String stateDirectory;
};

ProtocolOutput::ProtocolOutput() : impl(std::make_unique<Impl>()) {}

ProtocolOutput::~ProtocolOutput() { stop(); }

void ProtocolOutput::stop() {
    if (impl != nullptr) impl->writer.stop();
}

void ProtocolOutput::setStateDirectory(juce::String directory) {
    impl->stateDirectory = std::move(directory);
}

bool ProtocolOutput::publishPluginState(const PluginStateData& state, PluginStateSpec& output,
                                        juce::String& error) const {
    output.parameterValues = state.parameterValues;
    output.bypassed = state.bypassed;
    output.programIndex = state.programIndex;
    output.stateFilePath.reset();
    if (state.stateData.isEmpty()) return true;
    if (impl->stateDirectory.isEmpty()) {
        error = "The plugin state directory is unavailable.";
        return false;
    }
    const auto directory = juce::File(impl->stateDirectory);
    if (!directory.createDirectory() && !directory.isDirectory()) {
        error = "The plugin state directory could not be created: " + impl->stateDirectory;
        return false;
    }
    const auto file = directory.getChildFile(juce::Uuid().toString() + ".vststate");
    juce::TemporaryFile temporary(file);
    if (!temporary.getFile().replaceWithData(state.stateData.getData(),
                                             state.stateData.getSize())) {
        error = "A plugin state file could not be written: " + file.getFullPathName();
        return false;
    }
    if (!temporary.overwriteTargetFileWithTemporary()) {
        error = "A plugin state file could not be finalized: " + file.getFullPathName();
        return false;
    }
    output.stateFilePath = file.getFullPathName();
    return true;
}

void ProtocolOutput::writeEnvelope(const juce::var& envelope) {
    impl->writer.enqueue(line(envelope), OutputKind::control);
}

void ProtocolOutput::writeEvent(const SidecarEventSpec& event) {
    auto encoded = line(encodeEvent(event));
    if (std::holds_alternative<OutputBlockSpec>(event)) {
        impl->writer.enqueueOutputBlock(std::move(encoded));
    } else if (const auto* observed = std::get_if<PluginStateObservedSpec>(&event)) {
        const auto key = observed->timeline
                             ? "plugin-state:" + deviceKey(observed->projectId, observed->deviceId)
                             : "plugin-state:" + deviceKey(observed->rigId, observed->deviceId);
        impl->writer.enqueueState(key, std::move(encoded));
    } else if (std::holds_alternative<AudioStatusSpec>(event)) {
        impl->writer.enqueueState("audio-status", std::move(encoded));
    } else if (std::holds_alternative<AudioMetersSpec>(event) ||
               std::holds_alternative<TransportStatusSpec>(event)) {
        impl->writer.enqueue(std::move(encoded), OutputKind::telemetry);
    } else {
        impl->writer.enqueue(std::move(encoded), OutputKind::control);
    }
}

void ProtocolOutput::writePluginStateObserved(const PluginStateObservedSpec& event) {
    auto encoded = line(encodeEvent(event));
    if (event.isFinal) {
        impl->writer.enqueueClosingState(std::move(encoded));
    } else {
        const auto key = event.timeline
                             ? "plugin-state:" + deviceKey(event.projectId, event.deviceId)
                             : "plugin-state:" + deviceKey(event.rigId, event.deviceId);
        impl->writer.enqueueState(std::move(key), std::move(encoded));
    }
}

}  // namespace riffra
