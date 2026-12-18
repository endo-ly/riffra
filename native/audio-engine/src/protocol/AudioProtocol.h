#pragma once

#include <JuceHeader.h>

#include <memory>
#if !JUCE_WINDOWS
#include <csignal>
#endif

#include "contract/SidecarMessages.h"

namespace riffra {

/// Owns the ordered protocol output lanes. The owning component owns this
/// instance directly and stops it after joining every producer thread.
class ProtocolOutput final {
public:
    ProtocolOutput();
    ~ProtocolOutput();
    ProtocolOutput(const ProtocolOutput&) = delete;
    ProtocolOutput& operator=(const ProtocolOutput&) = delete;

    /// Stops the writer thread after flushing queued control messages.
    void stop();

    /// Sets the directory where captured plugin state files are written.
    void setStateDirectory(juce::String directory);
    /// Writes captured raw plugin state to a uniquely named file and returns
    /// its wire projection.
    [[nodiscard]] bool publishPluginState(const PluginStateData& state, PluginStateSpec& output,
                                          juce::String& error) const;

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

}  // namespace riffra
