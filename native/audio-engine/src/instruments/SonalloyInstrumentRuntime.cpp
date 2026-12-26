#include "SonalloyInstrumentRuntime.h"

#include <algorithm>
#include <cmath>
#include <exception>
#include <limits>
#include <utility>

namespace riffra {
namespace {

SonalloyStringView stringView(const juce::String& value) noexcept {
    return {value.toRawUTF8(), static_cast<std::size_t>(value.getNumBytesAsUTF8())};
}

const char* diagnosticSeverityName(const std::uint32_t severity) noexcept {
    switch (severity) {
        case 0:
            return "error";
        case 1:
            return "warning";
        case 2:
            return "info";
        default:
            return "unknown";
    }
}

std::string_view rawTextView(const juce::String& value) noexcept {
    const auto bytes = value.getNumBytesAsUTF8();
    return bytes > 0 ? std::string_view(value.toRawUTF8(), static_cast<std::size_t>(bytes))
                     : std::string_view();
}

juce::String diagnosticText(const SonalloyStringView value) {
    if (value.data == nullptr || value.length == 0) return {};
    constexpr int kMaximumDiagnosticText = 512;
    return juce::String::fromUTF8(value.data, static_cast<int>(std::min<std::size_t>(
                                                  value.length, kMaximumDiagnosticText)))
        .trim();
}

}  // namespace

void SonalloyInstrumentRuntime::CompiledCache::trim() {
    const std::lock_guard lock(mutex);
    trimLocked();
}

std::size_t SonalloyInstrumentRuntime::CompiledCache::size() const {
    const std::lock_guard lock(mutex);
    return entries.size();
}

std::size_t SonalloyInstrumentRuntime::CompiledCache::KeyHash::operator()(
    const Key& key) const noexcept {
    auto hash = key.definitionHash;
    const auto combine = [&hash](const std::size_t value) {
        hash ^= value + static_cast<std::size_t>(0x9e3779b9u) + (hash << 6) + (hash >> 2);
    };
    combine(key.definitionBytes);
    combine(key.directoryHash);
    combine(std::hash<double>{}(key.sampleRate));
    combine(std::hash<int>{}(key.blockSize));
    return hash;
}

SonalloyInstrumentRuntime::CompiledCache::Key SonalloyInstrumentRuntime::CompiledCache::makeKey(
    const juce::String& definitionJson, const juce::String& definitionBaseDir,
    const double sampleRate, const int blockSize) noexcept {
    return {
        std::hash<std::string_view>{}(rawTextView(definitionJson)),
        static_cast<std::size_t>(definitionJson.getNumBytesAsUTF8()),
        std::hash<std::string_view>{}(rawTextView(definitionBaseDir)),
        sampleRate,
        blockSize,
    };
}

bool SonalloyInstrumentRuntime::CompiledCache::matches(const Entry& entry,
                                                       const juce::String& definitionJson,
                                                       const juce::String& definitionBaseDir) {
    return entry.definition == definitionJson && entry.directory == definitionBaseDir;
}

void SonalloyInstrumentRuntime::CompiledCache::trimLocked() {
    if (activeSampleRate <= 0.0 || activeBlockSize <= 0) return;
    for (auto entry = entries.begin(); entry != entries.end();) {
        const auto staleEnvironment = entry->first.sampleRate != activeSampleRate ||
                                      entry->first.blockSize != activeBlockSize;
        if (staleEnvironment && entry->second.compiled.use_count() == 1)
            entry = entries.erase(entry);
        else
            ++entry;
    }
}

std::shared_ptr<SonalloyCompiledInstrument> SonalloyInstrumentRuntime::CompiledCache::compileOrGet(
    const juce::String& definitionJson, const juce::String& definitionBaseDir,
    const double sampleRate, const int blockSize, juce::String& error) {
    const auto key = makeKey(definitionJson, definitionBaseDir, sampleRate, blockSize);
    std::shared_ptr<CompileJob> job;
    bool leading = false;
    {
        const std::lock_guard lock(mutex);
        activeSampleRate = sampleRate;
        activeBlockSize = blockSize;
        const auto found = entries.find(key);
        if (found != entries.end() && matches(found->second, definitionJson, definitionBaseDir))
            return found->second.compiled;
        if (const auto pending = inFlight.find(key); pending != inFlight.end()) {
            if (pending->second->definition == definitionJson &&
                pending->second->directory == definitionBaseDir) {
                job = pending->second;
            }
        } else {
            job = std::make_shared<CompileJob>();
            job->definition = definitionJson;
            job->directory = definitionBaseDir;
            inFlight.emplace(key, job);
            leading = true;
        }
    }
    if (job == nullptr)
        return compileDefinition(definitionJson, definitionBaseDir, sampleRate, blockSize, error);
    if (!leading) {
        std::unique_lock guard(job->mutex);
        job->completed.wait(guard, [&job] { return job->done; });
        if (job->compiled == nullptr) error = job->error;
        return job->compiled;
    }
    std::shared_ptr<SonalloyCompiledInstrument> compiled;
    std::exception_ptr exception;
    try {
        compiled =
            compileDefinition(definitionJson, definitionBaseDir, sampleRate, blockSize, error);
    } catch (...) {
        exception = std::current_exception();
        if (error.isEmpty()) error = "Instrument compilation raised an unexpected exception.";
    }
    {
        const std::lock_guard lock(mutex);
        inFlight.erase(key);
        if (compiled != nullptr) {
            entries.insert_or_assign(key, Entry{definitionJson, definitionBaseDir, compiled});
            trimLocked();
        }
    }
    {
        const std::lock_guard lock(job->mutex);
        job->compiled = compiled;
        if (compiled == nullptr) job->error = error;
        job->done = true;
    }
    job->completed.notify_all();
    if (exception != nullptr) std::rethrow_exception(exception);
    return compiled;
}

void SonalloyInstrumentRuntime::CompiledDeleter::operator()(
    SonalloyCompiledInstrument* const value) const noexcept {
    if (value != nullptr) sonalloy_compiled_destroy(value);
}

void SonalloyInstrumentRuntime::DiagnosticsDeleter::operator()(
    SonalloyDiagnostics* const value) const noexcept {
    if (value != nullptr) sonalloy_diagnostics_destroy(value);
}

void SonalloyInstrumentRuntime::RuntimeDeleter::operator()(
    SonalloyRuntime* const value) const noexcept {
    if (value != nullptr) sonalloy_runtime_destroy(value);
}

SonalloyInstrumentRuntime::SonalloyInstrumentRuntime(CompiledPtr compiled, RuntimePtr runtime,
                                                     const int blockSize, const int latencySamples)
    : compiled(std::move(compiled)),
      runtime(std::move(runtime)),
      blockSize(blockSize),
      reportedLatencySamples(latencySamples) {
    inputBuffer.setSize(2, blockSize);
}

std::unique_ptr<SonalloyInstrumentRuntime> SonalloyInstrumentRuntime::create(
    const juce::String& definitionJson, const juce::String& definitionBaseDir,
    const double sampleRate, const int blockSize, juce::String& error, CompiledCache* cache) {
    const auto compiled =
        cache != nullptr
            ? cache->compileOrGet(definitionJson, definitionBaseDir, sampleRate, blockSize, error)
            : compileDefinition(definitionJson, definitionBaseDir, sampleRate, blockSize, error);
    if (compiled == nullptr) return nullptr;
    const SonalloyProcessSpec spec{sampleRate, static_cast<std::uint32_t>(blockSize),
                                   sonalloy_compiled_required_input_channels(compiled.get()), 2};
    const auto latency = static_cast<int>(
        std::min<std::uint32_t>(sonalloy_compiled_reported_latency_frames(compiled.get()),
                                static_cast<std::uint32_t>(std::numeric_limits<int>::max())));
    SonalloyRuntime* runtimeRaw = nullptr;
    auto runtimeResult = sonalloy_runtime_create(compiled.get(), &runtimeRaw);
    RuntimePtr runtime(runtimeRaw);
    if (runtimeResult != SONALLOY_OK || runtime == nullptr) {
        error = "Instrument runtime creation failed: " + resultName(runtimeResult) + ".";
        return nullptr;
    }
    runtimeResult = sonalloy_runtime_prepare(runtime.get(), spec);
    if (runtimeResult != SONALLOY_OK) {
        error = "Instrument runtime preparation failed: " + resultName(runtimeResult) + ".";
        return nullptr;
    }
    runtimeResult = sonalloy_runtime_activate(runtime.get());
    if (runtimeResult != SONALLOY_OK) {
        error = "Instrument runtime activation failed: " + resultName(runtimeResult) + ".";
        return nullptr;
    }
    return std::unique_ptr<SonalloyInstrumentRuntime>(
        new SonalloyInstrumentRuntime(std::move(compiled), std::move(runtime), blockSize, latency));
}

SonalloyInstrumentRuntime::CompiledPtr SonalloyInstrumentRuntime::compileDefinition(
    const juce::String& definitionJson, const juce::String& definitionBaseDir,
    const double sampleRate, const int blockSize, juce::String& error) {
    if (definitionJson.isEmpty() || definitionBaseDir.isEmpty() || !std::isfinite(sampleRate) ||
        sampleRate <= 0.0 || blockSize <= 0) {
        error = "Instrument definition or process specification is invalid.";
        return nullptr;
    }
    SonalloyDefinitionInfo definitionInfo{};
    SonalloyDiagnostics* inspectDiagnosticsRaw = nullptr;
    const auto inspectResult =
        sonalloy_inspect_json(stringView(definitionJson), stringView(definitionBaseDir),
                              &definitionInfo, &inspectDiagnosticsRaw);
    std::unique_ptr<SonalloyDiagnostics, DiagnosticsDeleter> inspectDiagnostics(
        inspectDiagnosticsRaw);
    if (inspectResult != SONALLOY_OK) {
        error = diagnosticsSummary(inspectDiagnostics.get(), inspectResult);
        return nullptr;
    }
    if (!acceptsRequiredInputChannels(definitionInfo.required_input_channels)) {
        error = "This instrument requires an audio input route that Riffra does not support yet.";
        return nullptr;
    }
    const SonalloyProcessSpec compileSpec{sampleRate, static_cast<std::uint32_t>(blockSize),
                                          definitionInfo.required_input_channels, 2};
    SonalloyCompiledInstrument* compiledRaw = nullptr;
    SonalloyDiagnostics* diagnosticsRaw = nullptr;
    const auto result =
        sonalloy_compile_json(stringView(definitionJson), stringView(definitionBaseDir),
                              compileSpec, &compiledRaw, &diagnosticsRaw);
    std::unique_ptr<SonalloyDiagnostics, DiagnosticsDeleter> diagnostics(diagnosticsRaw);
    CompiledPtr compiled(compiledRaw, CompiledDeleter{});
    if (result != SONALLOY_OK || compiled == nullptr) {
        error = diagnosticsSummary(diagnostics.get(), result);
        return nullptr;
    }
    return compiled;
}

juce::String SonalloyInstrumentRuntime::diagnosticsSummary(
    const SonalloyDiagnostics* const diagnostics, const SonalloyResult result) {
    juce::String summary = "Instrument definition compilation failed: " + resultName(result);
    if (diagnostics == nullptr) return summary + ".";
    const auto count = std::min<std::uint32_t>(sonalloy_diagnostics_count(diagnostics), 8);
    for (std::uint32_t index = 0; index < count; ++index) {
        SonalloyDiagnosticView diagnostic{};
        if (sonalloy_diagnostics_get(diagnostics, index, &diagnostic) != SONALLOY_OK) continue;
        const auto path = diagnosticText(diagnostic.path);
        const auto message = diagnosticText(diagnostic.message);
        const auto detail = diagnosticText(diagnostic.detail);
        summary += " [" + juce::String(static_cast<int>(diagnostic.code)) + "/" +
                   diagnosticSeverityName(diagnostic.severity) + "]";
        if (path.isNotEmpty()) summary += " " + path + ":";
        if (message.isNotEmpty()) summary += " " + message;
        if (detail.isNotEmpty()) summary += " (" + detail + ")";
    }
    return summary + ".";
}

juce::String SonalloyInstrumentRuntime::resultName(const SonalloyResult result) {
    switch (result) {
        case SONALLOY_OK:
            return "ok";
        case SONALLOY_INVALID_ARGUMENT:
            return "invalid argument";
        case SONALLOY_INVALID_STATE:
            return "invalid state";
        case SONALLOY_COMPILE_FAILED:
            return "compile failed";
        case SONALLOY_PREPARE_FAILED:
            return "prepare failed";
        case SONALLOY_PROCESS_FAILED:
            return "process failed";
        case SONALLOY_UPDATE_INCOMPATIBLE:
            return "incompatible update";
        case SONALLOY_UPDATE_CAPACITY_EXCEEDED:
            return "update capacity exceeded";
        case SONALLOY_TRANSITION_BUSY:
            return "transition busy";
        case SONALLOY_INTERNAL_PANIC:
            return "internal panic";
        default:
            return "unknown failure";
    }
}

bool SonalloyInstrumentRuntime::isLoaded() const noexcept {
    return compiled != nullptr && runtime != nullptr;
}

void SonalloyInstrumentRuntime::clearOutputs(float* const* outputChannels,
                                             const int outputChannelCount,
                                             const int numSamples) noexcept {
    if (outputChannels == nullptr || numSamples <= 0) return;
    for (int channel = 0; channel < outputChannelCount; ++channel)
        if (outputChannels[channel] != nullptr)
            juce::FloatVectorOperations::clear(outputChannels[channel], numSamples);
}

void SonalloyInstrumentRuntime::clearActiveNotes() noexcept {
    for (auto& note : activeNotes) note.active = false;
}

bool SonalloyInstrumentRuntime::resetRuntimeInCallback() noexcept {
    clearActiveNotes();
    absoluteFrame = 0;
    nextNoteId = std::uint64_t{1} << 63;
    if (runtime == nullptr) return false;
    const auto result = sonalloy_runtime_reset(runtime.get());
    if (result != SONALLOY_OK) {
        lastFaultCode.store(static_cast<std::uint32_t>(result), std::memory_order_release);
        return false;
    }
    return true;
}

void SonalloyInstrumentRuntime::failBlock(const std::uint32_t code, float* const* outputChannels,
                                          const int outputChannelCount,
                                          const int numSamples) noexcept {
    lastFaultCode.store(code, std::memory_order_release);
    midiGeneration.fetch_add(1, std::memory_order_acq_rel);
    (void)resetRuntimeInCallback();
    clearOutputs(outputChannels, outputChannelCount, numSamples);
}

bool SonalloyInstrumentRuntime::appendEvent(SonalloyEvent event,
                                            std::uint32_t& eventCount) noexcept {
    if (eventCount >= events.size()) return false;
    event.sample_offset = std::min<std::uint32_t>(
        event.sample_offset, static_cast<std::uint32_t>(std::max(0, blockSize - 1)));
    auto insertion = eventCount;
    const auto category = instrumentEventCategory(event);
    while (insertion > 0) {
        const auto& previous = events[insertion - 1];
        if (previous.sample_offset < event.sample_offset ||
            (previous.sample_offset == event.sample_offset &&
             instrumentEventCategory(previous) <= category))
            break;
        events[insertion] = previous;
        --insertion;
    }
    events[insertion] = event;
    ++eventCount;
    return true;
}

SonalloyInstrumentRuntime::ActiveNote* SonalloyInstrumentRuntime::allocateActiveNote() noexcept {
    for (auto& note : activeNotes)
        if (!note.active) return &note;
    return nullptr;
}

SonalloyInstrumentRuntime::ActiveNote* SonalloyInstrumentRuntime::findLatestActiveNote(
    const std::uint8_t channel, const std::uint8_t noteNumber,
    const std::uint32_t sampleOffset) noexcept {
    ActiveNote* latest = nullptr;
    for (auto& note : activeNotes) {
        if (!note.active || note.channel != channel || note.noteNumber != noteNumber) continue;
        // Events at the same sample offset are delivered with Note Off before
        // Note On. A Note On already collected at this offset therefore cannot
        // be the voice released by this Note Off, even when input MIDI order
        // placed it first.
        if (note.startedBlock == processBlockSerial && note.startedSampleOffset >= sampleOffset)
            continue;
        if (latest == nullptr || note.startedOrder > latest->startedOrder) latest = &note;
    }
    return latest;
}

bool SonalloyInstrumentRuntime::appendNoteOn(const std::uint8_t channel,
                                             const std::uint8_t noteNumber,
                                             const std::uint8_t velocity,
                                             const std::uint32_t sampleOffset,
                                             std::uint32_t& eventCount) noexcept {
    auto* active = allocateActiveNote();
    if (active == nullptr) return false;
    if (nextNoteId == 0) return false;
    const auto noteId = nextNoteId++;
    active->active = true;
    active->channel = channel;
    active->noteNumber = noteNumber;
    active->noteId = noteId;
    active->startedOrder = noteId;
    active->startedBlock = processBlockSerial;
    active->startedSampleOffset = sampleOffset;
    SonalloyEvent event{};
    event.sample_offset = sampleOffset;
    event.event_type = SONALLOY_EVENT_NOTE_ON;
    event.note_id = noteId;
    event.note_number = active->noteNumber;
    event.velocity = velocity;
    return appendEvent(event, eventCount);
}

bool SonalloyInstrumentRuntime::appendNoteOff(const std::uint8_t channel,
                                              const std::uint8_t noteNumber,
                                              const std::uint32_t sampleOffset,
                                              std::uint32_t& eventCount) noexcept {
    auto* active = findLatestActiveNote(channel, noteNumber, sampleOffset);
    if (active == nullptr) return true;
    SonalloyEvent event{};
    event.sample_offset = sampleOffset;
    event.event_type = SONALLOY_EVENT_NOTE_OFF;
    event.note_id = active->noteId;
    active->active = false;
    return appendEvent(event, eventCount);
}

bool SonalloyInstrumentRuntime::appendMidiBytes(const std::uint8_t* const data,
                                                const std::size_t size,
                                                const std::uint32_t sampleOffset,
                                                std::uint32_t& eventCount) noexcept {
    if (data == nullptr || size == 0 || (data[0] & 0x80u) == 0) return true;
    const auto status = static_cast<std::uint8_t>(data[0] & 0xf0u);
    const auto channel = static_cast<std::uint8_t>((data[0] & 0x0fu) + 1u);
    if ((status == 0x80u || status == 0x90u || status == 0xb0u || status == 0xe0u) && size < 3)
        return true;
    if (status == 0xd0u && size < 2) return true;

    if (status == 0x80u || status == 0x90u) {
        const auto noteNumber = static_cast<std::uint8_t>(data[1] & 0x7fu);
        if (status == 0x80u) return appendNoteOff(channel, noteNumber, sampleOffset, eventCount);
        const auto velocity = static_cast<std::uint8_t>(data[2] & 0x7fu);
        return velocity == 0
                   ? appendNoteOff(channel, noteNumber, sampleOffset, eventCount)
                   : appendNoteOn(channel, noteNumber, velocity, sampleOffset, eventCount);
    }

    SonalloyEvent event{};
    event.sample_offset = sampleOffset;
    if (status == 0xb0u) {
        const auto controller = static_cast<std::uint8_t>(data[1] & 0x7fu);
        if (controller == 64) {
            event.event_type = SONALLOY_EVENT_SUSTAIN;
            event.bool_value = (data[2] & 0x7fu) >= 64 ? 1 : 0;
        } else if (controller == 1) {
            event.event_type = SONALLOY_EVENT_MOD_WHEEL;
            event.value = static_cast<float>(data[2] & 0x7fu) / 127.0f;
        } else {
            return true;
        }
    } else if (status == 0xe0u) {
        event.event_type = SONALLOY_EVENT_PITCH_BEND;
        const auto value = static_cast<int>((data[1] & 0x7fu) | ((data[2] & 0x7fu) << 7));
        event.value = static_cast<float>(value - 8192) / 8192.0f;
    } else if (status == 0xd0u) {
        event.event_type = SONALLOY_EVENT_AFTERTOUCH;
        event.value = static_cast<float>(data[1] & 0x7fu) / 127.0f;
    } else {
        return true;
    }
    return appendEvent(event, eventCount);
}

bool SonalloyInstrumentRuntime::appendPendingMidi(const PendingMidi& pending,
                                                  std::uint32_t& eventCount) noexcept {
    return appendMidiBytes(pending.bytes.data(), pending.size, 0, eventCount);
}

bool SonalloyInstrumentRuntime::enqueueMidi(const juce::MidiMessage& message) noexcept {
    if (!isLoaded()) return false;
    const auto size = message.getRawDataSize();
    if (size <= 0 || static_cast<std::size_t>(size) > PendingMidi::kMaximumMessageBytes) {
        droppedMidi.fetch_add(1, std::memory_order_relaxed);
        return false;
    }
    PendingMidi pending;
    pending.generation = midiGeneration.load(std::memory_order_acquire);
    pending.size = static_cast<std::uint16_t>(size);
    std::copy_n(message.getRawData(), size, pending.bytes.begin());
    return pendingMidi.tryPush(pending);
}

bool SonalloyInstrumentRuntime::prepareTimelineMidiCapacity(const std::size_t eventCapacity,
                                                            juce::String& error) noexcept {
    if (eventCapacity <= kMaximumTimelineEventsPerBlock) return true;
    error = "Timeline MIDI requires more events per block than the instrument supports.";
    return false;
}

void SonalloyInstrumentRuntime::allNotesOff() noexcept {
    if (!resetPending.exchange(true, std::memory_order_acq_rel))
        midiGeneration.fetch_add(1, std::memory_order_acq_rel);
}

void SonalloyInstrumentRuntime::resetForTransportDiscontinuity() noexcept {
    if (!resetPending.exchange(true, std::memory_order_acq_rel))
        midiGeneration.fetch_add(1, std::memory_order_acq_rel);
}

int SonalloyInstrumentRuntime::latencySamples() const noexcept { return reportedLatencySamples; }

int SonalloyInstrumentRuntime::tailSamples() const noexcept { return 0; }

void SonalloyInstrumentRuntime::setBypassed(const bool shouldBypass) noexcept {
    bypassed.store(shouldBypass, std::memory_order_release);
}

void SonalloyInstrumentRuntime::process(float* const* outputChannels, const int outputChannelCount,
                                        const int numSamples, const juce::MidiBuffer* const midi,
                                        const InstrumentProcessContext& context) noexcept {
    clearOutputs(outputChannels, outputChannelCount, numSamples);
    if (!isLoaded() || numSamples <= 0) return;
    if (outputChannelCount != 2 || outputChannels == nullptr || outputChannels[0] == nullptr ||
        outputChannels[1] == nullptr) {
        failBlock(SONALLOY_INVALID_ARGUMENT, outputChannels, outputChannelCount, numSamples);
        return;
    }
    if (resetPending.exchange(false, std::memory_order_acq_rel) && !resetRuntimeInCallback()) {
        failBlock(SONALLOY_INVALID_STATE, outputChannels, outputChannelCount, numSamples);
        return;
    }
    if (context.timelineEventCount > kMaximumTimelineEventsPerBlock ||
        (context.timelineEventCount > 0 && context.timelineEvents == nullptr)) {
        failBlock(SONALLOY_INVALID_ARGUMENT, outputChannels, outputChannelCount, numSamples);
        return;
    }

    ++processBlockSerial;
    const auto midiGenerationForBlock = midiGeneration.load(std::memory_order_acquire);
    const auto chunkSize = std::max(1, blockSize);
    std::size_t timelineEventsUsed = 0;
    int processed = 0;
    while (processed < numSamples) {
        const auto count = std::min(chunkSize, numSamples - processed);
        if (!processChunk(outputChannels, outputChannelCount, processed, count, midi, context,
                          midiGenerationForBlock, timelineEventsUsed)) {
            failBlock(SONALLOY_INTERNAL_PANIC, outputChannels, outputChannelCount, numSamples);
            return;
        }
        processed += count;
    }
    if (bypassed.load(std::memory_order_acquire))
        clearOutputs(outputChannels, outputChannelCount, numSamples);
}

bool SonalloyInstrumentRuntime::processChunk(float* const* outputChannels,
                                             const int outputChannelCount, const int chunkOffset,
                                             const int numSamples,
                                             const juce::MidiBuffer* const midi,
                                             const InstrumentProcessContext& context,
                                             const std::uint64_t midiGenerationForBlock,
                                             std::size_t& timelineEventsUsed) noexcept {
    std::uint32_t eventCount = 0;
    PendingMidi pending;
    if (chunkOffset == 0) {
        while (pendingMidi.tryPop(pending)) {
            if (pending.generation < midiGenerationForBlock) continue;
            if (!appendPendingMidi(pending, eventCount)) return false;
        }
    }
    const auto liveEventCount = eventCount;
    if (midi != nullptr) {
        for (const auto metadata : *midi) {
            if (metadata.samplePosition < chunkOffset ||
                metadata.samplePosition >= chunkOffset + numSamples)
                continue;
            if (metadata.data == nullptr || metadata.numBytes <= 0 || metadata.samplePosition < 0 ||
                !appendMidiBytes(metadata.data, static_cast<std::size_t>(metadata.numBytes),
                                 static_cast<std::uint32_t>(metadata.samplePosition - chunkOffset),
                                 eventCount))
                return false;
            if (eventCount - liveEventCount > kMaximumTimelineEventsPerBlock) return false;
        }
    }
    for (std::size_t index = 0; index < context.timelineEventCount; ++index) {
        const auto& event = context.timelineEvents[index];
        const auto offset = static_cast<int>(event.sample_offset);
        if (offset < chunkOffset || offset >= chunkOffset + numSamples) continue;
        if (eventCount >= kMaximumEventsPerBlock ||
            ++timelineEventsUsed > kMaximumTimelineEventsPerBlock ||
            ((event.event_type == SONALLOY_EVENT_PARAMETER_CHANGE ||
              event.event_type == SONALLOY_EVENT_PARAMETER_RAMP) &&
             event.parameter_catalog_revision !=
                 sonalloy_compiled_parameter_catalog_revision(compiled.get())))
            return false;
        // Timeline events arrive in scheduler order (tick before same-tick
        // category), so preserve that sequence verbatim at each sample.
        auto position = eventCount++;
        while (position > 0 && events[position - 1].sample_offset > event.sample_offset) {
            events[position] = events[position - 1];
            --position;
        }
        events[position] = event;
        events[position].sample_offset = static_cast<std::uint32_t>(offset - chunkOffset);
    }
    const auto inputChannels = requiredInputChannels();
    if (inputChannels > 0) {
        if (context.externalInput == nullptr || context.externalInputChannelCount != 2)
            return false;
        for (int sample = 0; sample < numSamples; ++sample) {
            inputBuffer.setSample(0, sample,
                                  inputChannels == 1
                                      ? (context.externalInput[0][chunkOffset + sample] +
                                         context.externalInput[1][chunkOffset + sample]) *
                                            0.5f
                                      : context.externalInput[0][chunkOffset + sample]);
            if (inputChannels == 2)
                inputBuffer.setSample(1, sample, context.externalInput[1][chunkOffset + sample]);
        }
    }
    SonalloyProcessContext processContext{
        absoluteFrame,
        context.tempoBpm,
        context.beatPosition,
        context.barPosition,
        context.timeSignatureNumerator,
        context.timeSignatureDenominator,
        context.playing ? SONALLOY_TRANSPORT_PLAYING : SONALLOY_TRANSPORT_STOPPED,
    };
    float* chunkOutputs[2] = {outputChannels[0] + chunkOffset, outputChannels[1] + chunkOffset};
    const auto result = sonalloy_runtime_process(
        runtime.get(), &processContext, events.data(), eventCount,
        inputChannels == 0 ? nullptr : inputBuffer.getArrayOfReadPointers(), inputChannels,
        chunkOutputs, 2, static_cast<std::uint32_t>(numSamples));
    if (result != SONALLOY_OK) return false;
    absoluteFrame += static_cast<std::uint64_t>(numSamples);
    return true;
}
std::uint32_t SonalloyInstrumentRuntime::faultCode() const noexcept {
    return lastFaultCode.load(std::memory_order_acquire);
}

std::uint64_t SonalloyInstrumentRuntime::droppedMidiEvents() const noexcept {
    return droppedMidi.load(std::memory_order_acquire) + pendingMidi.droppedPushes();
}

std::uint32_t SonalloyInstrumentRuntime::requiredInputChannels() const noexcept {
    return sonalloy_compiled_required_input_channels(compiled.get());
}

bool SonalloyInstrumentRuntime::prepareParameterEvent(SonalloyEvent& event,
                                                      const juce::String& parameter,
                                                      juce::String& error) const {
    const auto handleResult = sonalloy_compiled_parameter_handle(
        compiled.get(), stringView(parameter), &event.parameter_handle);
    if (handleResult != SONALLOY_OK) {
        error = "Unknown instrument parameter: " + parameter;
        return false;
    }
    const auto normalized = sonalloy_compiled_parameter_normalize(
        compiled.get(), event.parameter_handle, event.value, &event.value);
    if (normalized != SONALLOY_OK) {
        error = "Instrument parameter value is out of range: " + parameter;
        return false;
    }
    if (event.event_type == SONALLOY_EVENT_PARAMETER_RAMP) {
        const auto normalizedStart = sonalloy_compiled_parameter_normalize(
            compiled.get(), event.parameter_handle, event.start_value, &event.start_value);
        if (normalizedStart != SONALLOY_OK) {
            error = "Instrument parameter start value is out of range: " + parameter;
            return false;
        }
    }
    event.parameter_catalog_revision = sonalloy_compiled_parameter_catalog_revision(compiled.get());
    return true;
}

}  // namespace riffra
