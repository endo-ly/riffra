#pragma once

#include <sonalloy.h>

#include <array>
#include <atomic>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

#include "InstrumentRuntime.h"
#include "concurrency/BoundedMpmcQueue.h"

namespace riffra {

/// Runs a compiled Riffra Sonalloy instrument through the pinned C API.
class SonalloyInstrumentRuntime final : public InstrumentRuntime {
public:
    /// Compiled instruments shared by every runtime that uses the same definition
    /// at the same process specification.
    class CompiledCache final {
    public:
        /// Returns the shared compiled instrument for one process specification,
        /// compiling it once even when several threads miss it at the same time.
        ///
        /// `error` receives the diagnostics of an invalid or failed definition.
        [[nodiscard]] std::shared_ptr<SonalloyCompiledInstrument> compileOrGet(
            const juce::String& definitionJson, const juce::String& definitionBaseDir,
            double sampleRate, int blockSize, juce::String& error);

        /// Drops unreferenced compilations built for older audio environments.
        void trim();

        /// Number of retained compiled instruments.
        [[nodiscard]] std::size_t size() const;

    private:
        /// Identity of one compilation. Equality covers every field, so a hash
        /// collision is verified against the definition text before it is reused.
        struct Key final {
            std::size_t definitionHash = 0;
            std::size_t definitionBytes = 0;
            std::size_t directoryHash = 0;
            double sampleRate = 0.0;
            int blockSize = 0;

            bool operator==(const Key&) const noexcept = default;
        };

        struct KeyHash final {
            [[nodiscard]] std::size_t operator()(const Key& key) const noexcept;
        };

        struct Entry final {
            juce::String definition;
            juce::String directory;
            std::shared_ptr<SonalloyCompiledInstrument> compiled;
        };

        /// One compilation in progress that every waiting thread shares.
        struct CompileJob final {
            juce::String definition;
            juce::String directory;
            std::mutex mutex;
            std::condition_variable completed;
            std::shared_ptr<SonalloyCompiledInstrument> compiled;
            juce::String error;
            bool done = false;
        };

        using EntryMap = std::unordered_map<Key, Entry, KeyHash>;
        using JobMap = std::unordered_map<Key, std::shared_ptr<CompileJob>, KeyHash>;

        [[nodiscard]] static Key makeKey(const juce::String& definitionJson,
                                         const juce::String& definitionBaseDir, double sampleRate,
                                         int blockSize) noexcept;
        [[nodiscard]] static bool matches(const Entry& entry, const juce::String& definitionJson,
                                          const juce::String& definitionBaseDir);
        /// Drops unreferenced compilations built for older audio environments. Requires the lock.
        void trimLocked();

        mutable std::mutex mutex;
        EntryMap entries;
        JobMap inFlight;
        double activeSampleRate = 0.0;
        int activeBlockSize = 0;
    };
    [[nodiscard]] static std::unique_ptr<SonalloyInstrumentRuntime> create(
        const juce::String& definitionJson, const juce::String& definitionBaseDir,
        double sampleRate, int blockSize, juce::String& error, CompiledCache* cache = nullptr);

    /// Returns whether Riffra can execute a Sonalloy definition's required input route.
    [[nodiscard]] static constexpr bool acceptsRequiredInputChannels(
        std::uint32_t requiredInputChannels) noexcept {
        return requiredInputChannels <= 2;
    }

    ~SonalloyInstrumentRuntime() override = default;

    [[nodiscard]] bool isLoaded() const noexcept override;
    void process(float* const* outputChannels, int outputChannelCount, int numSamples,
                 const juce::MidiBuffer* midi,
                 const InstrumentProcessContext& context) noexcept override;
    [[nodiscard]] bool enqueueMidi(const juce::MidiMessage& message) noexcept override;
    [[nodiscard]] bool prepareTimelineMidiCapacity(std::size_t eventCapacity,
                                                   juce::String& error) noexcept override;
    void allNotesOff() noexcept override;
    void resetForTransportDiscontinuity() noexcept override;
    [[nodiscard]] int latencySamples() const noexcept override;
    [[nodiscard]] int tailSamples() const noexcept override;
    void setBypassed(bool shouldBypass) noexcept override;
    [[nodiscard]] const char* typeName() const noexcept override { return "Sonalloy"; }

    [[nodiscard]] std::uint32_t faultCode() const noexcept override;
    [[nodiscard]] std::uint64_t droppedMidiEvents() const noexcept override;
    [[nodiscard]] bool prepareParameterEvent(SonalloyEvent& event, const juce::String& parameter,
                                             juce::String& error) const;
    [[nodiscard]] std::uint32_t requiredInputChannels() const noexcept;

private:
    struct CompiledDeleter final {
        void operator()(SonalloyCompiledInstrument* value) const noexcept;
    };
    struct DiagnosticsDeleter final {
        void operator()(SonalloyDiagnostics* value) const noexcept;
    };
    struct RuntimeDeleter final {
        void operator()(SonalloyRuntime* value) const noexcept;
    };
    using CompiledPtr = std::shared_ptr<SonalloyCompiledInstrument>;
    using RuntimePtr = std::unique_ptr<SonalloyRuntime, RuntimeDeleter>;

    struct PendingMidi final {
        static constexpr std::size_t kMaximumMessageBytes = 256;
        std::array<std::uint8_t, kMaximumMessageBytes> bytes{};
        std::uint16_t size = 0;
        std::uint64_t generation = 0;
    };

    struct ActiveNote final {
        bool active = false;
        std::uint8_t channel = 0;
        std::uint8_t noteNumber = 0;
        std::uint64_t noteId = 0;
        std::uint64_t startedOrder = 0;
        std::uint64_t startedBlock = 0;
        std::uint32_t startedSampleOffset = 0;
    };

    // The Sonalloy callback accepts at most 1024 events. Reserve the full
    // live queue headroom so Timeline and live MIDI can share one callback.
    static constexpr std::size_t kMaximumEventsPerBlock = 1024;
    static constexpr std::size_t kMaximumActiveNotes = 4096;
    static constexpr std::size_t kMaximumPendingMidi = 256;
    static constexpr std::size_t kMaximumTimelineEventsPerBlock =
        kMaximumEventsPerBlock - kMaximumPendingMidi;

    SonalloyInstrumentRuntime(CompiledPtr compiled, RuntimePtr runtime, int blockSize,
                              int latencySamples);

    [[nodiscard]] static CompiledPtr compileDefinition(const juce::String& definitionJson,
                                                       const juce::String& definitionBaseDir,
                                                       double sampleRate, int blockSize,
                                                       juce::String& error);
    [[nodiscard]] static juce::String diagnosticsSummary(const SonalloyDiagnostics* diagnostics,
                                                         SonalloyResult result);
    [[nodiscard]] bool appendMidiBytes(const std::uint8_t* data, std::size_t size,
                                       std::uint32_t sampleOffset,
                                       std::uint32_t& eventCount) noexcept;
    [[nodiscard]] bool appendPendingMidi(const PendingMidi& pending,
                                         std::uint32_t& eventCount) noexcept;
    [[nodiscard]] bool appendNoteOn(std::uint8_t channel, std::uint8_t noteNumber,
                                    std::uint8_t velocity, std::uint32_t sampleOffset,
                                    std::uint32_t& eventCount) noexcept;
    [[nodiscard]] bool appendNoteOff(std::uint8_t channel, std::uint8_t noteNumber,
                                     std::uint32_t sampleOffset,
                                     std::uint32_t& eventCount) noexcept;
    [[nodiscard]] bool appendEvent(SonalloyEvent event, std::uint32_t& eventCount) noexcept;
    [[nodiscard]] bool resetRuntimeInCallback() noexcept;
    /// Processes one prepared-buffer-sized slice of a callback.
    [[nodiscard]] bool processChunk(float* const* outputChannels, int outputChannelCount,
                                    int chunkOffset, int numSamples, const juce::MidiBuffer* midi,
                                    const InstrumentProcessContext& context,
                                    std::uint64_t midiGenerationForBlock,
                                    std::size_t& timelineEventsUsed) noexcept;
    void failBlock(std::uint32_t code, float* const* outputChannels, int outputChannelCount,
                   int numSamples) noexcept;
    void clearOutputs(float* const* outputChannels, int outputChannelCount,
                      int numSamples) noexcept;
    void clearActiveNotes() noexcept;
    [[nodiscard]] ActiveNote* findLatestActiveNote(std::uint8_t channel, std::uint8_t noteNumber,
                                                   std::uint32_t sampleOffset) noexcept;
    [[nodiscard]] ActiveNote* allocateActiveNote() noexcept;
    [[nodiscard]] static juce::String resultName(SonalloyResult result);

    CompiledPtr compiled;
    RuntimePtr runtime;
    BoundedMpmcQueue<PendingMidi, kMaximumPendingMidi> pendingMidi;
    std::array<SonalloyEvent, kMaximumEventsPerBlock> events{};
    std::array<ActiveNote, kMaximumActiveNotes> activeNotes{};
    std::atomic<bool> resetPending{false};
    std::atomic<std::uint64_t> midiGeneration{0};
    std::atomic<bool> bypassed{false};
    std::atomic<std::uint32_t> lastFaultCode{0};
    std::atomic<std::uint64_t> droppedMidi{0};
    std::uint64_t absoluteFrame = 0;
    std::uint64_t nextNoteId = std::uint64_t{1} << 63;
    std::uint64_t processBlockSerial = 0;
    int blockSize = 0;
    int reportedLatencySamples = 0;
    juce::AudioBuffer<float> inputBuffer;
};

}  // namespace riffra
