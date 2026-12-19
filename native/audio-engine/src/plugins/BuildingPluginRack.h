#pragma once
#include <JuceHeader.h>

#include <cstdint>
#include <memory>
#include <optional>
#include <vector>

#include "PluginRackHelpers.h"
#include "contract/ExecutionGraph.h"

namespace riffra {

class LivePluginRack;
class PluginRackTestPeer;

/// Builds and restores a plugin instance away from the audio thread, then
/// publishes it as an immutable LivePluginRack.
class BuildingPluginRack final {
public:
    BuildingPluginRack(const BuildingPluginRack&) = delete;
    BuildingPluginRack& operator=(const BuildingPluginRack&) = delete;
    BuildingPluginRack(BuildingPluginRack&&) noexcept = default;
    BuildingPluginRack& operator=(BuildingPluginRack&&) noexcept = default;
    ~BuildingPluginRack();

    [[nodiscard]] static std::optional<BuildingPluginRack> load(const PluginLoadRequest& request,
                                                                double sampleRate, int blockSize,
                                                                juce::String& error);

    [[nodiscard]] bool applyPersistedState(const PluginStateSpec& state, juce::String& error);
    [[nodiscard]] bool applyProgram(std::uint32_t programIndex, juce::String& error);
    void applyParameterValues(const std::vector<float>& values);
    void setBypassed(bool bypassed);
    [[nodiscard]] bool isInstrument() const noexcept;

    /// Transfers the prepared instance to a LivePluginRack. Only callable once.
    [[nodiscard]] std::shared_ptr<LivePluginRack> publish() &&;

private:
    friend class PluginRackTestPeer;
    explicit BuildingPluginRack(std::unique_ptr<LivePluginRack> rack) noexcept;

    [[nodiscard]] bool applyStateData(const PluginStateData& state,
                                      const std::optional<juce::String>& stateFilePath,
                                      juce::String& error) noexcept;

    std::unique_ptr<LivePluginRack> live;
    PluginLoadObserver loadObserver;
};

}  // namespace riffra
