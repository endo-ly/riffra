#pragma once
#include <JuceHeader.h>

#include <array>
#include <atomic>
#include <cstdint>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <vector>

#include "CrashBreadcrumb.h"
#include "PluginRackHelpers.h"
#include "PluginTransportPosition.h"
#include "automation/AutomationRuntime.h"
#include "concurrency/BoundedMpmcQueue.h"
#include "contract/ExecutionGraph.h"
#include "contract/LoadProgress.h"

namespace riffra {

class BuildingPluginRack;
class PluginEditorHost;
class PluginRackTestPeer;

/// Published execution instance of one VST3 plugin. Construction and state
/// restoration belong exclusively to BuildingPluginRack.
class LivePluginRack final {
public:
    LivePluginRack(const LivePluginRack&) = delete;
    LivePluginRack& operator=(const LivePluginRack&) = delete;
    LivePluginRack(LivePluginRack&&) = delete;
    LivePluginRack& operator=(LivePluginRack&&) = delete;
    ~LivePluginRack();

    [[nodiscard]] const PluginIdentity& identity() const noexcept { return pluginIdentity; }
    [[nodiscard]] std::optional<std::uint32_t> persistedProgramIndex() const noexcept {
        return persistedProgramIndexValue;
    }
    [[nodiscard]] std::string persistedStateHash() const { return persistedStateHashValue; }
    void updatePersistedStateHash(std::string hash) { persistedStateHashValue = std::move(hash); }
    [[nodiscard]] std::uint64_t nextEditToken() noexcept;
    [[nodiscard]] std::uint64_t latestEditToken() const noexcept;

    void reset() noexcept;
    /// Audio owner restores static parameter values without serializing plugin state.
    void restoreAutomation() noexcept;
    void beginAutomationRead() noexcept { automationActive.store(true, std::memory_order_release); }
    [[nodiscard]] bool isAutomationActive() const noexcept {
        return automationActive.load(std::memory_order_acquire);
    }

    void setBypassed(bool shouldBypass) noexcept;
    [[nodiscard]] bool enqueueParameterUpdate(int index, float value) noexcept;
    [[nodiscard]] std::vector<float> readParameterValues() const;
    [[nodiscard]] std::optional<PluginStateData> captureState(juce::String& error) const;
    void markStateDirty() noexcept { staticStateDirty.store(true, std::memory_order_release); }

    void process(const float* const* inputChannelData, int numInputChannels,
                 const float* const* auxInputChannelData, int numAuxInputChannels,
                 float* const* outputChannelData, int numOutputChannels, int numSamples,
                 const juce::MidiBuffer* timelineMidi = nullptr,
                 std::span<PluginParameterAutomation> automation = {},
                 std::int64_t timelineSample = 0, bool playing = false,
                 const PluginTransportPosition* transport = nullptr) noexcept;
    [[nodiscard]] bool enqueueMidi(const juce::MidiMessage& message) noexcept;
    [[nodiscard]] bool prepareTimelineMidiCapacity(std::size_t eventCapacity,
                                                   juce::String& error) noexcept;
    void notifyTransportStopped(const PluginTransportPosition& transport, int numSamples) noexcept;
    void allNotesOff() noexcept;
    [[nodiscard]] bool isLoaded() const noexcept;
    [[nodiscard]] bool isInstrument() const noexcept;
    [[nodiscard]] int latencySamples() const noexcept;
    [[nodiscard]] int tailSamples() const noexcept;
    [[nodiscard]] bool hasPendingActivity() const noexcept;
    [[nodiscard]] std::uint64_t droppedMidiEvents() const noexcept;
    [[nodiscard]] PluginRackStatus status() const;
    [[nodiscard]] std::vector<PluginParameterInfo> parameters() const;
    [[nodiscard]] std::optional<PluginParameterReadback> parameterReadback(
        int index, juce::String& error) const;
    [[nodiscard]] std::optional<float> resolveParameterDisplay(int index, const juce::String& text,
                                                               bool nearest,
                                                               juce::String& error) const;
    [[nodiscard]] std::optional<juce::String> readParameterDisplayValue(int index, float value,
                                                                        juce::String& error) const;
    [[nodiscard]] std::optional<PluginParameterAutomation> bindAutomation(
        const juce::String& parameterId, AutomationRuntime lane, const PluginStateSpec& state,
        bool stepped, AutomationBindingFailure& failure, juce::String& error);
    [[nodiscard]] bool setAutomationPreview(const juce::String& parameterId,
                                            std::uint64_t previewToken, std::optional<float> value,
                                            juce::String& error);
    [[nodiscard]] PluginProgramStatus programStatus() const;
    [[nodiscard]] bool hasPrograms() const noexcept;
    [[nodiscard]] bool hasEditor() const noexcept;
    [[nodiscard]] std::size_t parameterCount() const noexcept;
    void addProcessorListener(juce::AudioProcessorListener& listener) noexcept;
    void removeProcessorListener(juce::AudioProcessorListener& listener) noexcept;
    /// Notifies the plugin host of parameter values the audio thread applied
    /// without notifying it. Message Thread only.
    void notifyHostParameterChanges() noexcept;
    /// Consumes the host-applied marker for one parameter, if present.
    [[nodiscard]] bool consumeHostAppliedParameter(int index) noexcept;
    [[nodiscard]] bool isHostEditInProgress() const noexcept {
        return hostEditInProgress.load(std::memory_order_acquire);
    }
    /// Drains queued parameter changes and processes one control block when the
    /// callback guard can be acquired. Audio or control thread.
    [[nodiscard]] bool processControlBlock() noexcept;
    /// Rejects edits while automation owns the static values.
    [[nodiscard]] bool canEditParameters(juce::String& error) const noexcept;

private:
    friend class BuildingPluginRack;
    friend class PluginEditorHost;
    friend class PluginRackTestPeer;
    friend class TimelineEngine;

    static constexpr std::size_t kMaximumPanicMidiEvents = 16 * 3;
    static constexpr std::size_t kMidiEventOverhead = sizeof(std::int32_t) + sizeof(std::uint16_t);

    struct ParameterQueue final {
        using DirtyWord = std::uint64_t;
        static constexpr std::size_t kBitsPerWord = 64;

        explicit ParameterQueue(std::size_t parameterCount)
            : capacity(parameterCount),
              dirtyWordCount(parameterCount / kBitsPerWord + (parameterCount % kBitsPerWord != 0)) {
        }

        static constexpr DirtyWord dirtyBit(std::size_t index) noexcept {
            return DirtyWord{1} << (index % kBitsPerWord);
        }

        struct Restore final {
            juce::AudioProcessorParameter* parameter = nullptr;
            float value = 0.0f;
        };
        const std::size_t capacity;
        const std::size_t dirtyWordCount;
        std::unique_ptr<Restore[]> automationRestore;
        std::unique_ptr<std::atomic<float>[]> values;
        std::unique_ptr<std::atomic<DirtyWord>[]> dirtyWords;
        /// Parameters the audio thread applied without notifying the host.
        std::unique_ptr<std::atomic<DirtyWord>[]> notifyWords;
        std::unique_ptr<AutomationPreviewValue[]> automationPreview;
        std::atomic<bool> hasDirty{false};
    };

    struct ProcessorLayout final {
        PluginSidechainCapability sidechain;
        std::vector<int> auxInputOffsets;
        int processChannels = 0;
    };

    class PendingMidi final {
    public:
        static constexpr std::size_t kCapacity = 256;
        static constexpr std::size_t kMaximumMessageBytes = 256;

        void reset();
        [[nodiscard]] bool add(const juce::MidiMessage& message) noexcept;
        void appendTo(juce::MidiBuffer& destination, int sampleCount) noexcept;
        void recordDropped() noexcept;
        [[nodiscard]] std::uint64_t droppedEvents() const noexcept;
        [[nodiscard]] bool hasPending() const noexcept {
            return pendingCount.load(std::memory_order_acquire) > 0;
        }

    private:
        struct Event final {
            std::array<std::uint8_t, kMaximumMessageBytes> bytes{};
            std::uint16_t size = 0;
        };
        BoundedMpmcQueue<Event, kCapacity> messages;
        std::atomic<std::size_t> pendingCount{0};
        std::atomic<std::uint64_t> droppedEventsCount{0};
    };

    class PlayHead final : public juce::AudioPlayHead {
    public:
        juce::Optional<PositionInfo> getPosition() const override { return position; }
        PositionInfo position;
    };

    LivePluginRack();

    [[nodiscard]] bool updateParameterCount();
    [[nodiscard]] bool syncParameterQueue(std::size_t count) noexcept;
    [[nodiscard]] static std::unique_ptr<ParameterQueue> makeParameterQueue(
        std::size_t count) noexcept;
    bool allocateParameterQueue(std::size_t count, juce::String& error) noexcept;
    void clearQueuedParameters() noexcept;
    void refreshPreparedLatencySamples() noexcept;
    [[nodiscard]] juce::AudioProcessorEditor* createEditorIfNeeded(juce::String& error);
    [[nodiscard]] juce::String currentPluginName() const;
    [[nodiscard]] std::string crashBreadcrumbPayload(const char* stage) const;
    [[nodiscard]] static std::optional<PluginLoadError> configureProcessor(
        juce::AudioProcessor& processor, double sampleRate, int blockSize,
        PluginProcessingMode mode, bool sidechainInput, ProcessorLayout& layout);
    void adoptProcessorLayout(const ProcessorLayout& layout, int blockSize) noexcept;
    [[nodiscard]] std::vector<float> currentParameterValues() const;
    void applyQueuedParameterChanges() noexcept;
    void restoreAutomationLocked() noexcept;
    void applyAutomation(std::span<PluginParameterAutomation> bindings, std::int64_t timelineSample,
                         bool playing) noexcept;
    void queueParameterValue(int index, float value) noexcept;
    [[nodiscard]] bool hasQueuedParameterChanges() const noexcept;
    [[nodiscard]] float latestParameterValue(std::size_t offset,
                                             const juce::AudioProcessorParameter& parameter) const;
    std::optional<float> parameterValueForText(int index, const juce::String& text, bool nearest,
                                               juce::String& error) const;
    [[nodiscard]] std::optional<juce::String> parameterDisplayValue(int index, float value,
                                                                    juce::String& error) const;
    void setTransportPosition(const PluginTransportPosition& transport) noexcept;

    juce::AudioBuffer<float> controlBuffer;
    juce::MidiBuffer controlMidi;
    std::atomic<std::uint64_t> requestedControlSequence{0};
    std::atomic<std::uint64_t> completedControlSequence{0};
    std::atomic<std::uint64_t> cancelledControlSequence{0};

    std::shared_ptr<juce::AudioProcessor> plugin;
    std::unique_ptr<ParameterQueue> parameterQueue;
    juce::AudioBuffer<float> auxInputBuffer;
    juce::AudioBuffer<float> auxProcessBuffer;
    std::vector<float*> processPointers;
    std::vector<int> auxInputOffsets;
    int processChannelCount = 0;
    std::atomic<int> preparedLatencySamples{0};
    int preparedTailSamples = 0;
    PendingMidi pendingMidi;
    juce::MidiBuffer processMidi;
    mutable juce::SpinLock callbackGuard;
    mutable juce::CriticalSection statusLock;
    std::atomic<std::size_t> cachedParameterCount{0};
    PluginIdentity pluginIdentity;
    juce::String pluginDeviceId;
    juce::String pluginPath;
    juce::String pluginName;
    std::optional<std::uint32_t> persistedProgramIndexValue;
    std::string persistedStateHashValue;
    std::atomic<std::uint64_t> editToken{0};
    std::array<char, CrashBreadcrumb::kBufferBytes> processBreadcrumb{};
    std::size_t processBreadcrumbLength = 0;
    std::atomic<double> preparedSampleRate{0.0};
    std::atomic<int> preparedBlockSize{0};
    std::atomic<int> pluginInputChannels{0};
    std::atomic<int> pluginOutputChannels{0};
    std::atomic<int> pluginAuxInputChannels{0};
    std::atomic<bool> pluginIsInstrument{false};
    std::atomic<bool> pluginSidechainAvailable{false};
    std::atomic<bool> pluginSidechainMono{false};
    std::atomic<bool> pluginSidechainStereo{false};
    std::optional<juce::String> sidechainUnavailableReason;
    std::atomic<bool> hostEditInProgress{false};
    std::atomic<int> cachedProgramCount{0};
    std::atomic<bool> cachedHasEditor{false};
    std::atomic<bool> loaded{false};
    std::atomic<std::uint64_t> bypassedBlocks{0};
    std::atomic<std::uint64_t> processedBlocks{0};
    std::atomic<std::uint64_t> transitionBlocks{0};
    std::atomic<std::uint64_t> loadCount{0};
    std::atomic<std::uint64_t> destroyCount{0};
    std::atomic<bool> bypassed{false};
    std::atomic<bool> panicPending{false};
    std::atomic<bool> automationActive{false};
    const PluginParameterAutomation* activeBindings = nullptr;
    std::size_t activeBindingCount = 0;
    mutable std::optional<PluginStateData> staticState;
    mutable std::atomic<bool> staticStateDirty{true};
    mutable bool staticParameterValuesLoaded = true;
    PlayHead playHead;
};

}  // namespace riffra
