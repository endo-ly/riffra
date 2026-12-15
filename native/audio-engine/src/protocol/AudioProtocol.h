#pragma once

#include <JuceHeader.h>

#include <memory>
#if !JUCE_WINDOWS
#include <csignal>
#endif

#include "contract/SidecarMessages.h"

namespace riffra {

/// Owns the ordered protocol output lanes for the process lifetime.
class ProtocolOutput final {
public:
    ProtocolOutput();
    ~ProtocolOutput();
    ProtocolOutput(const ProtocolOutput&) = delete;
    ProtocolOutput& operator=(const ProtocolOutput&) = delete;

    /// Stops the writer thread after flushing queued control messages.
    void stop();

    void writeEnvelope(const juce::var& envelope);
    void writeEvent(const SidecarEventSpec& event);
    void writeClosingPluginState(const PluginStateChangedSpec& event);
    void writeClosingRigPluginState(const RigPluginStateChangedSpec& event);

private:
    class Impl;
    std::unique_ptr<Impl> impl;
};

/// Ignores SIGPIPE on POSIX so a closed parent channel does not terminate the process.
inline void ignoreBrokenPipeSignal() noexcept {
#if !JUCE_WINDOWS
    std::signal(SIGPIPE, SIG_IGN);
#endif
}

/// Writes an encoded response or error envelope on the ordered control lane.
void writeControlEnvelope(const juce::var& envelope);

/// Writes one event on the output lane its type requires.
///
/// `ready`, `fault`, and `recordingComplete` are ordering barriers,
/// `audioStatus` and plugin events keep only their latest value per key, and
/// meters and transport status are lossy telemetry.
void writeEvent(const SidecarEventSpec& event);

/// Writes an editor's final state on the ordered control lane.
void writeClosingPluginState(const PluginStateChangedSpec& event);

/// Writes a rig editor's final state on the ordered control lane.
void writeClosingRigPluginState(const RigPluginStateChangedSpec& event);

}  // namespace riffra
