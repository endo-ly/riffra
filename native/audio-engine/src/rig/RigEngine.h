#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <memory>
#include <vector>

#include "contract/ExecutionGraph.h"
#include "plugins/PluginChain.h"

namespace riffra {

/// Plays one rig outside the Project: the selected physical input runs
/// through an ordered VST3 effect chain at the rig's gain.
///
/// Plugin construction and state application happen on the VST lifecycle
/// thread. The audio thread only reads the published, prepared instance.
class RigEngine final {
public:
    RigEngine() = default;
    ~RigEngine();

    RigEngine(const RigEngine&) = delete;
    RigEngine& operator=(const RigEngine&) = delete;

    // Lifecycle thread only.
    /// Whether a projection keeps one prepared device instance and its editor.
    [[nodiscard]] bool projectionReusesDevice(const juce::String& deviceId,
                                              const RigProjectionSpec& projection,
                                              double sampleRate, int blockSize) const;
    /// Publishes the playing projection. A projection that keeps the prepared
    /// chain adopts its instances; plugin state changes through the device's
    /// editor, which edits the prepared instance directly.
    [[nodiscard]] bool install(const RigProjectionSpec& projection, double sampleRate,
                               int blockSize, juce::String& error);
    /// Fades out and destroys the published rig on the calling thread.
    void uninstall() noexcept;

    // Message thread only.
    /// Resets the processing state of the playing rig's devices while no block processes them.
    void resetDevices() noexcept;

    // Any control thread.
    /// The prepared rack of one device, kept alive while the handle exists.
    [[nodiscard]] std::shared_ptr<LivePluginRack> findRack(const juce::String& deviceId);
    [[nodiscard]] juce::String rigId();
    [[nodiscard]] std::uint64_t revision();
    /// Returns the gain reduction meters of any native compressor in the active rig.
    [[nodiscard]] std::vector<InternalEffectMeter> consumeInternalEffectMeters() const;

    // Audio thread only.
    /// Whether the rig is monitoring its input.
    [[nodiscard]] bool monitorsInput() noexcept;
    /// Physical input channel the playing rig monitors.
    [[nodiscard]] std::uint32_t inputChannel() noexcept;
    /// Adds the rig output to the mix.
    void mix(const float* const* inputChannels, int inputChannelCount, float* const* outputChannels,
             int outputChannelCount, int numSamples, double sampleRate) noexcept;

private:
    struct Installed final {
        RigProjectionSpec projection;
        /// Prepared chain of this projection; instances are shared with the
        /// previous projection that kept them.
        std::shared_ptr<PluginChain> chain;
        juce::AudioBuffer<float> renderBuffer;
        double sampleRate = 0.0;
        int blockSize = 0;
        std::int64_t sampleCounter = 0;
        std::atomic<bool> stopping{false};
        std::atomic<bool> faded{false};
        /// Realtime users of this instance. A replaced instance receives no new
        /// users, so waiting for this count to reach zero is bounded.
        std::atomic<int> users{0};
    };

    /// Pins one lookup of the published instance and announces that lookup so
    /// replacement never destroys an instance a reader is about to enter.
    class Use final {
    public:
        explicit Use(const RigEngine& owner) noexcept;
        ~Use();
        [[nodiscard]] Installed* get() const noexcept { return current; }

    private:
        const RigEngine& engine;
        Installed* current;
    };

    void reclaimRetired() noexcept;

    std::unique_ptr<Installed> owned;
    std::vector<std::unique_ptr<Installed>> retired;
    std::atomic<Installed*> active{nullptr};
    /// Readers between loading `active` and pinning the instance they loaded.
    mutable std::atomic<int> lookups{0};
};

}  // namespace riffra
