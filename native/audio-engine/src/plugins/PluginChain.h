#pragma once

#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <span>
#include <utility>
#include <vector>

#include "EffectRuntime.h"
#include "LivePluginRack.h"
#include "PluginThreadDispatch.h"
#include "concurrency/CancellationToken.h"
#include "contract/ExecutionGraph.h"
#include "effects/InternalEffectProcessor.h"

namespace riffra {

class InternalEffectRuntime;
class PluginChainTestPeer;
class TimelineEngineTestPeer;

/// Graph-owned main-input delays required to align an effect chain's sidechain inputs.
class PluginChainAlignment final {
public:
    bool prepare(const std::vector<juce::String>& deviceIds,
                 const std::vector<std::pair<juce::String, int>>& delays, int blockSize,
                 juce::String& error);
    void reset() noexcept;
    [[nodiscard]] int delaySamples(const juce::String& deviceId) const noexcept;
    [[nodiscard]] int latencySamples() const noexcept { return totalDelaySamples; }
    [[nodiscard]] bool hasDelays() const noexcept { return !delays.empty(); }
    [[nodiscard]] const float* const* delayedDeviceInput(std::size_t deviceIndex,
                                                         const float* const* channels,
                                                         int channelCount,
                                                         int sampleCount) noexcept;

private:
    struct Delay final {
        juce::String deviceId;
        int samples = 0;
        int position = 0;
        juce::AudioBuffer<float> ring;
    };

    std::vector<Delay> delays;
    std::vector<int> deviceDelayIndices;
    juce::AudioBuffer<float> delayedInputBuffer;
    int totalDelaySamples = 0;
};

/// Gain reduction of one native effect of a prepared chain.
struct InternalEffectMeter final {
    juce::String deviceId;
    float peakDb = 0.0f;
    float averageDb = 0.0f;
};

/// Side of one device an observation buffer copies.
enum class PluginChainTapPoint { input, output };

class PluginChain;

/// Prepared instances a chain may adopt instead of loading them again.
struct PluginChainReuse final {
    const PluginChain* previous = nullptr;
};

/// Ordered execution of one effect chain mixing VST3 plugins and native effects.
class PluginChain final {
public:
    using Reuse = PluginChainReuse;

    /// Prepares one runtime per projected device. Every plugin load and state
    /// restore runs as its own `pluginSteps` step; the chain is published only
    /// after all devices succeed, so a cancelled or failed load leaves no partial
    /// chain. Instances `reuse` still describes exactly are adopted instead of
    /// loaded, so editing one native effect never reloads adjacent plugins.
    bool load(const std::vector<EffectDeviceSpec>& devices,
              const std::vector<SidechainSendSpec>& sidechainSends, double sampleRate,
              int blockSize, PluginProcessingMode mode, juce::String& error,
              const juce::String& runtimeRole, const DeviceLoadObserver& observer = {},
              const PluginStepDispatch& pluginSteps = {},
              const CancellationToken* cancellation = nullptr, const Reuse& reuse = {});
    /// Publishes new parameter values and bypass of a projection into a chain
    /// that has not been made audible yet, applying the projection to the
    /// prepared instances it shares with earlier snapshots. Returns false when
    /// the projection needs new instances.
    [[nodiscard]] bool adopt(const std::vector<EffectDeviceSpec>& devices);
    /// Whether a projection for `device` reuses the prepared instance of `previous`.
    [[nodiscard]] static bool reusesDevice(const PluginChain& previous,
                                           const EffectDeviceSpec& device, double sampleRate,
                                           int blockSize) noexcept;
    void reset() noexcept;
    void allNotesOff() noexcept;
    void notifyTransportStopped(const PluginTransportPosition& transport, int numSamples) noexcept;
    void process(const float* const* inputChannels, int inputChannelCount,
                 float* const* outputChannels, int outputChannelCount, int sampleCount,
                 const juce::MidiBuffer* midi = nullptr,
                 std::span<PluginParameterAutomation> automation = {},
                 std::int64_t timelineSample = 0, bool playing = false,
                 PluginChainAlignment* inputAlignment = nullptr,
                 const PluginTransportPosition* transport = nullptr) noexcept;
    [[nodiscard]] int latencySamples() const noexcept;
    /// Latency from the chain input to the main input `deviceId` receives.
    [[nodiscard]] std::int64_t inputLatencySamples(
        const juce::String& deviceId, const PluginChainAlignment& alignment) const noexcept;
    [[nodiscard]] int tailSamples() const noexcept;
    [[nodiscard]] int size() const noexcept;
    [[nodiscard]] bool hasActiveSidechainInput(int sampleCount, float silencePeak) const noexcept;
    [[nodiscard]] bool hasPendingActivity() const noexcept;
    /// True when the enabled sidechain connections resolve to the same device targets as the
    /// prepared chain, so its auxiliary inputs stay valid.
    [[nodiscard]] bool usesSameSidechainTargets(
        const std::vector<SidechainSendSpec>& sidechainSends) const noexcept;
    /// Auxiliary input destination of a prepared sidechain target device.
    [[nodiscard]] juce::AudioBuffer<float>* sidechainBuffer(const juce::String& deviceId) noexcept;
    [[nodiscard]] const juce::AudioBuffer<float>* sidechainBuffer(
        const juce::String& deviceId) const noexcept;
    /// Prepares the buffer that receives the signal at `point` of one device on every `process`.
    /// Returns null when the chain does not own the device. Call while the audio thread is not
    /// processing.
    [[nodiscard]] const juce::AudioBuffer<float>* prepareTap(const juce::String& deviceId,
                                                             PluginChainTapPoint point,
                                                             int blockSize);
    void clearSidechainBuffers() noexcept;
    void resetSidechainState() noexcept;
    [[nodiscard]] EffectRuntime* findRuntime(const juce::String& deviceId) noexcept;
    [[nodiscard]] const EffectRuntime* findRuntime(const juce::String& deviceId) const noexcept;
    /// The prepared plugin of one VST3 device; null for a native effect.
    [[nodiscard]] LivePluginRack* findDevice(const juce::String& deviceId) noexcept;
    [[nodiscard]] const LivePluginRack* findDevice(const juce::String& deviceId) const noexcept;
    /// The prepared native effect of one device; null for a plugin.
    [[nodiscard]] InternalEffectRuntime* findInternalEffect(const juce::String& deviceId) noexcept;
    /// Moves the analysis state of every native effect forward by `numSamples`
    /// of input silence, so an idle-suspended graph matches an offline render.
    void advanceSilence(int numSamples) noexcept;
    /// Consumes the gain reduction meters of every native effect.
    [[nodiscard]] std::vector<InternalEffectMeter> consumeInternalEffectMeters();

private:
    friend class PluginChainTestPeer;
    friend class TimelineEngine;
    friend class TimelineEngineTestPeer;

    struct Device final {
        EffectDeviceSpec spec;
        std::shared_ptr<EffectRuntime> effect;
        juce::AudioBuffer<float> sidechainBuffer;
        PluginSidechainCapability sidechain;
        std::unique_ptr<juce::AudioBuffer<float>> inputTap;
        std::unique_ptr<juce::AudioBuffer<float>> outputTap;
        /// Projection applied to the reused plugin when the chain is adopted.
        std::optional<PendingPluginReuse> pendingReuse;
    };

    void prepareBuffers(int blockSize) noexcept;
    /// Sizes the device auxiliary input buffer; the runtime folds it to its enabled layout.
    void prepareSidechainInput(Device& device, int blockSize) noexcept;
    /// Enabled sidechain targets belonging to the supplied device chain.
    [[nodiscard]] static std::vector<juce::String> enabledSidechainTargets(
        const std::vector<juce::String>& deviceIds,
        const std::vector<SidechainSendSpec>& sidechainSends);
    struct ReusablePlugin final {
        std::shared_ptr<LivePluginRack> rack;
        std::optional<PluginReuseBranch> branch;
    };
    /// Whether two VST3 projections identify the same plugin source.
    [[nodiscard]] static bool samePluginSource(const Vst3EffectSpec& left,
                                               const Vst3EffectSpec& right) noexcept;
    /// The prepared plugin of a previous chain with the same source and format.
    [[nodiscard]] static std::optional<ReusablePlugin> findReusablePlugin(
        const PluginChain& previous, const Vst3EffectSpec& spec, double sampleRate, int blockSize);
    /// The prepared native effect of a previous chain that `spec` still describes exactly.
    [[nodiscard]] static std::shared_ptr<InternalEffectRuntime> adoptableInternalEffect(
        const Reuse& reuse, const NativeEffectSpec& spec);

    std::vector<Device> devices;
    double preparedSampleRate = 0.0;
    int preparedBlockSize = 0;
    std::vector<juce::String> sidechainTargets;
    juce::AudioBuffer<float> scratchBuffer;
};

}  // namespace riffra
