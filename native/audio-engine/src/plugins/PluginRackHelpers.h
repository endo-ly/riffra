#pragma once
#include <JuceHeader.h>

#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <vector>

#include "automation/AutomationRuntime.h"
#include "contract/ExecutionGraph.h"
#include "contract/LoadProgress.h"

namespace riffra {

class BuildingPluginRack;
class EffectRuntime;
class LivePluginRack;

/// Processing context a hosted plugin is prepared for (VST3 process mode).
enum class PluginProcessingMode {
    /// Blocks are processed inside a realtime audio callback.
    realtime,
    /// Blocks are processed ahead of realtime, so the plugin may take the time it needs.
    offline,
};

struct PluginLoadError final {
    juce::String scope;
    juce::String message;
};

/// Auxiliary input support of one plugin rack, probed from the plugin bus structure.
struct PluginSidechainCapability final {
    /// An auxiliary input bus is exposed after the main input bus.
    bool available = false;
    /// The auxiliary input bus accepts a mono layout.
    bool mono = false;
    /// The auxiliary input bus accepts a stereo layout.
    bool stereo = false;
    /// Channels of the currently enabled auxiliary layout (0, 1, or 2).
    int channels = 0;
    /// Why the auxiliary input cannot be used, when it cannot be.
    std::optional<juce::String> reason;
};

/// Prepared configuration and runtime counters of one plugin rack.
struct PluginRackStatus final {
    bool loaded = false;
    juce::String path;
    juce::String name;
    bool bypassed = false;
    double sampleRate = 0.0;
    int blockSize = 0;
    int inputChannels = 0;
    int outputChannels = 0;
    std::uint64_t bypassedBlocks = 0;
    std::uint64_t processedBlocks = 0;
    std::uint64_t transitionBlocks = 0;
    std::uint64_t droppedMidiEvents = 0;
    std::uint64_t loadCount = 0;
    std::uint64_t destroyCount = 0;
    PluginSidechainCapability sidechain;
};

/// One normalized discrete value and its plugin-provided text.
struct PluginParameterChoice final {
    float value = 0.0f;
    juce::String displayValue;
};

/// One host-visible plugin parameter.
struct PluginParameterInfo final {
    int index = 0;
    std::optional<juce::String> parameterId;
    juce::String name;
    float value = 0.0f;
    float defaultValue = 0.0f;
    bool automatable = false;
    juce::String displayValue;
    juce::String label;
    bool discrete = false;
    std::uint32_t stepCount = 0;
    std::vector<PluginParameterChoice> choices;
};

/// Programs exposed by a plugin, or the reason they could not be enumerated.
struct PluginProgramStatus final {
    /// Selected program, or -1 when the plugin reports none.
    int currentIndex = -1;
    /// Program names in index order.
    std::vector<juce::String> names;
    std::optional<juce::String> error;
};

/// Plugin-reported state of one parameter, read back after an application.
struct PluginParameterReadback final {
    float value = 0.0f;
    juce::String displayValue;
    juce::String label;
    bool discrete = false;
    std::uint32_t stepCount = 0;
};

/// Immutable-source identity of one prepared plugin instance.
struct PluginIdentity final {
    juce::String path;
    juce::String pluginIdentifier;
};

struct PluginLoadRequest final {
    juce::String path;
    juce::String deviceId;
    juce::String pluginIdentifier;
    PluginProcessingMode mode = PluginProcessingMode::realtime;
    bool sidechainInput = false;
    PluginLoadObserver observer;
};

/// Graph-owned binding of one automation lane; the device and parameter
/// references are resolved before publication.
struct PluginParameterAutomation final {
    /// Effect runtime this lane drives; null for a Track instrument lane.
    EffectRuntime* effect = nullptr;
    /// Catalog index of a native effect, VST3 parameter index of a plugin.
    std::size_t parameterIndex = 0;
    /// Value applied when no lane is written: physical for a native effect,
    /// normalized for a plugin.
    double staticValue = 0.0;
    /// Plugin parameter bound to the lane; null for a native effect.
    juce::AudioProcessorParameter* parameter = nullptr;
    AutomationRuntime lane;
    std::int64_t inputLatency = 0;
};

/// Why a projected automation lane could not be bound to this rack.
enum class AutomationBindingFailure { laneUnavailable, invalidParameter, unavailableStorage };

/// State captured from a live rack together with its latest edit token.
struct CapturedPluginState final {
    PluginStateData state;
    std::uint64_t editToken = 0;
    bool operator==(const CapturedPluginState&) const = default;
};

/// Selects the component matching a scan identifier from the descriptions of
/// one VST3 bundle, or the first component when no identifier is given.
[[nodiscard]] std::optional<juce::PluginDescription> selectPluginComponent(
    const juce::OwnedArray<juce::PluginDescription>& descriptions, const juce::String& identifier);

/// Process-wide lock around JUCE VST3 module registry interactions.
[[nodiscard]] juce::CriticalSection& vst3ModuleLock();

/// Content hash of one raw plugin state file, matching the canonical Base64
/// SHA-256 short hash used by the Host. Empty when no state file is supplied.
[[nodiscard]] std::string computePluginStateHash(const std::optional<juce::String>& stateFilePath);

/// Reuse branch of one projected plugin state against an existing live rack.
enum class PluginReuseBranch { acknowledged, parameterUpdate, rebuild };

[[nodiscard]] PluginReuseBranch classifyPluginReuse(const LivePluginRack& existing,
                                                    const PluginStateSpec& state);

/// Applies a Branch 1 or Branch 2 projection to an existing live rack.
void applyPluginReuse(LivePluginRack& existing, const PluginStateSpec& state,
                      PluginReuseBranch branch);

/// Applies the Branch 3 projection to a freshly built rack.
[[nodiscard]] bool applyBuildingPluginState(BuildingPluginRack& building,
                                            const PluginStateSpec& state,
                                            std::optional<std::uint32_t> existingProgramIndex,
                                            juce::String& error);

}  // namespace riffra
