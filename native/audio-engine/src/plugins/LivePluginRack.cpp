#include "LivePluginRack.h"

#include <algorithm>
#include <bit>
#include <cmath>
#include <exception>
#include <limits>
#include <map>
#include <new>
#include <regex>
#include <vector>

#include "FaultInjection.h"
#include "PluginRackHelpers.h"

namespace riffra {

LivePluginRack::LivePluginRack() {
    constexpr auto maximumMidiEvents = PendingMidi::kCapacity + kMaximumPanicMidiEvents;
    processMidi.ensureSize(maximumMidiEvents *
                           (PendingMidi::kMaximumMessageBytes + kMidiEventOverhead));
}

LivePluginRack::~LivePluginRack() {
    if (plugin == nullptr) return;
    try {
        FaultInjection::before(FaultStage::destroy);
        plugin->releaseResources();
    } catch (...) {
    }
    const juce::ScopedLock moduleGuard(vst3ModuleLock());
    plugin.reset();
}

void LivePluginRack::PendingMidi::reset() {
    Event ignored;
    while (messages.tryPopNonRealtime(ignored)) {
    }
    pendingCount.store(0, std::memory_order_release);
}

bool LivePluginRack::PendingMidi::add(const juce::MidiMessage& message) noexcept {
    const auto size = message.getRawDataSize();
    if (size <= 0 || static_cast<std::size_t>(size) > kMaximumMessageBytes) {
        droppedEventsCount.fetch_add(1, std::memory_order_relaxed);
        return false;
    }
    Event event;
    event.size = static_cast<std::uint16_t>(size);
    std::copy_n(message.getRawData(), size, event.bytes.begin());
    pendingCount.fetch_add(1, std::memory_order_release);
    if (!messages.tryPush(event)) {
        pendingCount.fetch_sub(1, std::memory_order_release);
        return false;
    }
    return true;
}

void LivePluginRack::PendingMidi::appendTo(juce::MidiBuffer& destination,
                                           const int sampleCount) noexcept {
    Event event;
    const auto sample = juce::jlimit(0, std::max(0, sampleCount - 1), 0);
    std::size_t popped = 0;
    while (messages.tryPop(event)) {
        ++popped;
        if (!destination.addEvent(event.bytes.data(), event.size, sample)) recordDropped();
    }
    if (popped > 0) pendingCount.fetch_sub(popped, std::memory_order_release);
}

void LivePluginRack::PendingMidi::recordDropped() noexcept {
    droppedEventsCount.fetch_add(1, std::memory_order_relaxed);
}

std::uint64_t LivePluginRack::PendingMidi::droppedEvents() const noexcept {
    return messages.droppedPushes() + droppedEventsCount.load(std::memory_order_acquire);
}

std::uint64_t LivePluginRack::nextEditToken() noexcept {
    return editToken.fetch_add(1, std::memory_order_acq_rel) + 1;
}

std::uint64_t LivePluginRack::latestEditToken() const noexcept {
    return editToken.load(std::memory_order_acquire);
}

std::optional<PluginLoadError> LivePluginRack::configureProcessor(
    juce::AudioProcessor& processor, const double sampleRate, const int blockSize,
    const PluginProcessingMode mode, const bool sidechainInput, ProcessorLayout& layout) {
    if (!std::isfinite(sampleRate) || sampleRate <= 0.0 || blockSize <= 0) {
        return PluginLoadError{
            "pluginInitialization",
            "VST3 initialization requires an active sample rate and block size.",
        };
    }
    if (processor.getBusCount(false) == 0) {
        return PluginLoadError{
            "pluginLayout",
            "The VST3 does not expose an audio output bus.",
        };
    }

    const auto layoutWithMainBuses = [&](const juce::AudioChannelSet& input,
                                         const juce::AudioChannelSet& output, const int auxBusIndex,
                                         const int auxChannels) {
        auto result = processor.getBusesLayout();
        for (auto& bus : result.inputBuses) bus = juce::AudioChannelSet::disabled();
        for (auto& bus : result.outputBuses) bus = juce::AudioChannelSet::disabled();
        if (!result.inputBuses.isEmpty()) result.inputBuses.set(0, input);
        if (!result.outputBuses.isEmpty()) result.outputBuses.set(0, output);
        if (auxBusIndex >= 0 && auxChannels > 0 && auxBusIndex < result.inputBuses.size())
            result.inputBuses.set(auxBusIndex, auxChannels == 1 ? juce::AudioChannelSet::mono()
                                                                : juce::AudioChannelSet::stereo());
        return result;
    };

    const bool hasInputBus = processor.getBusCount(true) > 0;
    const auto auxBusIndex = processor.getBusCount(true) >= 2 ? 1 : -1;
    const auto acceptsLayout = [&](const int mainChannels, const int auxChannels) {
        return processor.checkBusesLayoutSupported(layoutWithMainBuses(
            mainChannels == 1 ? juce::AudioChannelSet::mono() : juce::AudioChannelSet::stereo(),
            juce::AudioChannelSet::stereo(), auxBusIndex, auxChannels));
    };
    layout.sidechain.available = auxBusIndex >= 0 && hasInputBus;
    layout.sidechain.mono =
        layout.sidechain.available && (acceptsLayout(2, 1) || acceptsLayout(1, 1));
    layout.sidechain.stereo =
        layout.sidechain.available && (acceptsLayout(2, 2) || acceptsLayout(1, 2));
    const auto enableSidechainInput =
        sidechainInput && (layout.sidechain.mono || layout.sidechain.stereo);
    if (!layout.sidechain.available) {
        layout.sidechain.reason = "The VST3 does not expose an auxiliary input bus.";
    } else if (!layout.sidechain.mono && !layout.sidechain.stereo) {
        layout.sidechain.reason = "The VST3 does not support a mono or stereo auxiliary input.";
    }

    std::optional<juce::AudioProcessor::BusesLayout> selected;
    if (enableSidechainInput) {
        if (layout.sidechain.available) {
            for (const auto mainChannels : {2, 1}) {
                for (const auto auxChannels : {2, 1}) {
                    auto candidate = layoutWithMainBuses(
                        mainChannels == 1 ? juce::AudioChannelSet::mono()
                                          : juce::AudioChannelSet::stereo(),
                        juce::AudioChannelSet::stereo(), auxBusIndex, auxChannels);
                    if (processor.checkBusesLayoutSupported(candidate)) {
                        selected = candidate;
                        break;
                    }
                }
                if (selected) break;
            }
        }
    } else {
        std::vector<juce::AudioProcessor::BusesLayout> candidates;
        if (hasInputBus) {
            candidates.push_back(layoutWithMainBuses(juce::AudioChannelSet::stereo(),
                                                     juce::AudioChannelSet::stereo(), -1, 0));
            candidates.push_back(layoutWithMainBuses(juce::AudioChannelSet::mono(),
                                                     juce::AudioChannelSet::stereo(), -1, 0));
        } else {
            candidates.push_back(layoutWithMainBuses(juce::AudioChannelSet::disabled(),
                                                     juce::AudioChannelSet::stereo(), -1, 0));
        }
        const auto found =
            std::find_if(candidates.begin(), candidates.end(), [&processor](const auto& candidate) {
                return processor.checkBusesLayoutSupported(candidate);
            });
        if (found != candidates.end()) selected = *found;
    }
    if (!selected || !processor.setBusesLayout(*selected)) {
        return PluginLoadError{
            "pluginLayout",
            enableSidechainInput ? "The VST3 does not support a mono or stereo auxiliary input."
            : hasInputBus
                ? "The VST3 supports neither stereo-to-stereo nor mono-to-stereo processing."
                : "The VST3 does not support stereo output.",
        };
    }

    try {
        FaultInjection::before(FaultStage::prepare);
        processor.setNonRealtime(mode == PluginProcessingMode::offline);
        processor.setProcessingPrecision(juce::AudioProcessor::singlePrecision);
        processor.setRateAndBufferSizeDetails(sampleRate, blockSize);
        processor.prepareToPlay(sampleRate, blockSize);
        processor.reset();
    } catch (const std::exception& exception) {
        processor.releaseResources();
        return PluginLoadError{
            "pluginInitialization",
            "VST3 initialization raised an exception: " + juce::String(exception.what()),
        };
    } catch (...) {
        processor.releaseResources();
        return PluginLoadError{
            "pluginInitialization",
            "VST3 initialization failed with an unknown exception.",
        };
    }

    if (auxBusIndex >= 0)
        for (int channel = 0; channel < processor.getChannelCountOfBus(true, auxBusIndex);
             ++channel)
            layout.auxInputOffsets.push_back(
                processor.getChannelIndexInProcessBlockBuffer(true, auxBusIndex, channel));
    layout.sidechain.channels = static_cast<int>(layout.auxInputOffsets.size());
    auto inputChannels = 0;
    for (int bus = 0; bus < processor.getBusCount(true); ++bus)
        inputChannels += processor.getChannelCountOfBus(true, bus);
    auto outputChannels = 0;
    for (int bus = 0; bus < processor.getBusCount(false); ++bus)
        outputChannels += processor.getChannelCountOfBus(false, bus);
    layout.processChannels = juce::jmax(inputChannels, outputChannels);
    return std::nullopt;
}

void LivePluginRack::adoptProcessorLayout(const ProcessorLayout& layout,
                                          const int blockSize) noexcept {
    auxInputOffsets = layout.auxInputOffsets;
    processChannelCount = juce::jmax(layout.processChannels, 2);
    processPointers.assign(static_cast<std::size_t>(processChannelCount), nullptr);
    auxInputBuffer.setSize(static_cast<int>(layout.auxInputOffsets.size()), blockSize, false, true,
                           false);
    auxProcessBuffer.setSize(processChannelCount, blockSize, false, true, false);
    pluginAuxInputChannels.store(static_cast<int>(layout.auxInputOffsets.size()),
                                 std::memory_order_release);
    pluginSidechainAvailable.store(layout.sidechain.available, std::memory_order_release);
    pluginSidechainMono.store(layout.sidechain.mono, std::memory_order_release);
    pluginSidechainStereo.store(layout.sidechain.stereo, std::memory_order_release);
    const juce::ScopedLock guard(statusLock);
    sidechainUnavailableReason = layout.sidechain.reason;
}

void LivePluginRack::reset() noexcept {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin != nullptr) plugin->reset();
    panicPending.store(true, std::memory_order_release);
}

void LivePluginRack::setBypassed(const bool shouldBypass) noexcept {
    bypassed.store(shouldBypass, std::memory_order_release);
}

bool LivePluginRack::canEditParameters(juce::String& error) const noexcept {
    if (isAutomationActive()) {
        error = "device state editing is unavailable during automation read";
        return false;
    }
    return true;
}

bool LivePluginRack::enqueueMidi(const juce::MidiMessage& message) noexcept {
    if (!loaded.load(std::memory_order_acquire)) return false;
    return pendingMidi.add(message);
}

bool LivePluginRack::prepareTimelineMidiCapacity(const std::size_t eventCapacity,
                                                 juce::String& error) noexcept {
    constexpr auto bytesPerEvent = PendingMidi::kMaximumMessageBytes + kMidiEventOverhead;
    if (eventCapacity > (std::numeric_limits<int>::max() / bytesPerEvent) - PendingMidi::kCapacity -
                            kMaximumPanicMidiEvents) {
        error = "Timeline MIDI requires an audio buffer larger than the native runtime allows.";
        return false;
    }
    processMidi.ensureSize(static_cast<int>(
        (eventCapacity + PendingMidi::kCapacity + kMaximumPanicMidiEvents) * bytesPerEvent));
    return true;
}

void LivePluginRack::allNotesOff() noexcept { panicPending.store(true, std::memory_order_release); }

bool LivePluginRack::isLoaded() const noexcept { return loaded.load(std::memory_order_acquire); }

bool LivePluginRack::isInstrument() const noexcept {
    return loaded.load(std::memory_order_acquire) &&
           pluginIsInstrument.load(std::memory_order_acquire);
}

int LivePluginRack::latencySamples() const noexcept {
    return bypassed.load(std::memory_order_acquire)
               ? 0
               : preparedLatencySamples.load(std::memory_order_acquire);
}

int LivePluginRack::tailSamples() const noexcept { return preparedTailSamples; }

bool LivePluginRack::hasPendingActivity() const noexcept {
    const auto* queue = parameterQueue.get();
    return panicPending.load(std::memory_order_acquire) || pendingMidi.hasPending() ||
           (queue != nullptr && queue->hasDirty.load(std::memory_order_acquire));
}

std::uint64_t LivePluginRack::droppedMidiEvents() const noexcept {
    return pendingMidi.droppedEvents();
}

std::string LivePluginRack::crashBreadcrumbPayload(const char* const stage) const {
    const juce::ScopedLock guard(statusLock);
    return encodeCrashBreadcrumb(
        {pluginDeviceId.toStdString(), pluginPath.toStdString(), pluginName.toStdString(), stage});
}

bool LivePluginRack::processControlBlock() noexcept {
    const juce::SpinLock::ScopedTryLockType lock(callbackGuard);
    if (!lock.isLocked()) return false;
    if (plugin == nullptr || controlBuffer.getNumSamples() <= 0) return false;
    controlBuffer.clear();
    controlMidi.clear();
    {
        const ScopedCrashBreadcrumb breadcrumb(
            std::string_view(processBreadcrumb.data(), processBreadcrumbLength), false);
        plugin->processBlock(controlBuffer, controlMidi);
    }
    processedBlocks.fetch_add(1, std::memory_order_relaxed);
    completedControlSequence.store(requestedControlSequence.load(std::memory_order_acquire),
                                   std::memory_order_release);
    return true;
}

void LivePluginRack::process(const float* const* inputChannelData, const int numInputChannels,
                             const float* const* auxInputChannelData, const int numAuxInputChannels,
                             float* const* outputChannelData, const int numOutputChannels,
                             const int numSamples, const juce::MidiBuffer* const timelineMidi,
                             std::span<PluginParameterAutomation> automation,
                             const std::int64_t timelineSample, const bool playing,
                             const PluginTransportPosition* transport) noexcept {
    const juce::SpinLock::ScopedTryLockType instanceLock(callbackGuard);
    for (int channel = 0; channel < numOutputChannels; ++channel) {
        auto* output = outputChannelData[channel];
        if (output == nullptr) continue;
        const auto inputIndex = numInputChannels == 1 ? 0 : channel;
        const auto* input = inputIndex < numInputChannels ? inputChannelData[inputIndex] : nullptr;
        if (input == output) continue;
        if (input != nullptr)
            juce::FloatVectorOperations::copy(output, input, numSamples);
        else
            juce::FloatVectorOperations::clear(output, numSamples);
    }
    if (!instanceLock.isLocked()) return;

    auto* active = plugin.get();
    if (active == nullptr || numOutputChannels <= 0 || numSamples <= 0) return;
    applyQueuedParameterChanges();
    applyAutomation(automation, timelineSample, playing);
    if (bypassed.load(std::memory_order_acquire)) {
        bypassedBlocks.fetch_add(1, std::memory_order_relaxed);
        return;
    }

    const auto requiredOutputs = pluginOutputChannels.load(std::memory_order_acquire);
    for (int channel = requiredOutputs; channel < numOutputChannels; ++channel)
        if (outputChannelData[channel] != nullptr)
            juce::FloatVectorOperations::clear(outputChannelData[channel], numSamples);

    jassert(numOutputChannels <= processChannelCount);
    for (int channel = 0; channel < numOutputChannels; ++channel)
        processPointers[channel] = outputChannelData[channel];
    const auto auxChannels = static_cast<int>(auxInputOffsets.size());
    if (auxChannels > 0) {
        jassert(numSamples <= auxInputBuffer.getNumSamples());
        const auto* firstSource = numAuxInputChannels > 0 && auxInputChannelData != nullptr
                                      ? auxInputChannelData[0]
                                      : nullptr;
        const auto* secondSource = numAuxInputChannels > 1 && auxInputChannelData != nullptr
                                       ? auxInputChannelData[1]
                                       : nullptr;
        if (auxChannels == 1) {
            auto* target = auxInputBuffer.getWritePointer(0);
            if (firstSource == nullptr && secondSource == nullptr) {
                juce::FloatVectorOperations::clear(target, numSamples);
            } else if (firstSource == nullptr) {
                juce::FloatVectorOperations::copy(target, secondSource, numSamples);
            } else if (secondSource == nullptr) {
                juce::FloatVectorOperations::copy(target, firstSource, numSamples);
            } else {
                juce::FloatVectorOperations::add(target, firstSource, secondSource, numSamples);
                juce::FloatVectorOperations::multiply(target, 0.5f, numSamples);
            }
        } else {
            auto* firstTarget = auxInputBuffer.getWritePointer(0);
            auto* secondTarget = auxInputBuffer.getWritePointer(1);
            if (firstSource == nullptr && secondSource == nullptr) {
                juce::FloatVectorOperations::clear(firstTarget, numSamples);
                juce::FloatVectorOperations::clear(secondTarget, numSamples);
            } else if (firstSource == nullptr) {
                juce::FloatVectorOperations::copy(firstTarget, secondSource, numSamples);
                juce::FloatVectorOperations::copy(secondTarget, secondSource, numSamples);
            } else if (secondSource == nullptr) {
                juce::FloatVectorOperations::copy(firstTarget, firstSource, numSamples);
                juce::FloatVectorOperations::copy(secondTarget, firstSource, numSamples);
            } else {
                juce::FloatVectorOperations::copy(firstTarget, firstSource, numSamples);
                juce::FloatVectorOperations::copy(secondTarget, secondSource, numSamples);
            }
        }
        for (int channel = 0; channel < auxChannels; ++channel) {
            const auto offset = auxInputOffsets[channel];
            auto* scratch = auxProcessBuffer.getWritePointer(offset);
            juce::FloatVectorOperations::copy(scratch, auxInputBuffer.getReadPointer(channel),
                                              numSamples);
            processPointers[offset] = scratch;
        }
    }

    juce::AudioBuffer<float> buffer(processPointers.data(), processChannelCount, numSamples);
    processMidi.clear();
    if (panicPending.exchange(false, std::memory_order_acq_rel)) {
        for (int channel = 1; channel <= 16; ++channel) {
            if (!processMidi.addEvent(juce::MidiMessage::allNotesOff(channel), 0))
                pendingMidi.recordDropped();
            if (!processMidi.addEvent(juce::MidiMessage::allSoundOff(channel), 0))
                pendingMidi.recordDropped();
            if (!processMidi.addEvent(juce::MidiMessage::controllerEvent(channel, 64, 0), 0))
                pendingMidi.recordDropped();
        }
    }
    if (timelineMidi != nullptr) {
        for (const auto metadata : *timelineMidi) {
            if (metadata.data == nullptr || metadata.numBytes <= 0 ||
                static_cast<std::size_t>(metadata.numBytes) > PendingMidi::kMaximumMessageBytes) {
                pendingMidi.recordDropped();
                continue;
            }
            if (!processMidi.addEvent(metadata.data, metadata.numBytes, metadata.samplePosition)) {
                pendingMidi.recordDropped();
                continue;
            }
        }
    }
    pendingMidi.appendTo(processMidi, numSamples);
    if (transport != nullptr) setTransportPosition(*transport);
    {
        const ScopedCrashBreadcrumb breadcrumb(
            std::string_view(processBreadcrumb.data(), processBreadcrumbLength), false);
        active->processBlock(buffer, processMidi);
    }
    processedBlocks.fetch_add(1, std::memory_order_relaxed);
    completedControlSequence.store(requestedControlSequence.load(std::memory_order_acquire),
                                   std::memory_order_release);
}

void LivePluginRack::setTransportPosition(const PluginTransportPosition& transport) noexcept {
    auto& position = playHead.position;
    position.setTimeInSamples(transport.samplePosition);
    if (transport.sampleRate > 0.0)
        position.setTimeInSeconds(transport.samplePosition / transport.sampleRate);
    position.setPpqPosition(transport.ppqPosition);
    position.setBpm(transport.bpm);
    position.setPpqPositionOfLastBarStart(transport.lastBarStartPpq);
    position.setTimeSignature(
        juce::AudioPlayHead::TimeSignature{transport.numerator, transport.denominator});
    position.setIsPlaying(transport.playing);
    position.setIsRecording(transport.recording);
    position.setIsLooping(transport.looping);
    position.setLoopPoints(
        juce::AudioPlayHead::LoopPoints{transport.loopStartPpq, transport.loopEndPpq});
}

void LivePluginRack::notifyTransportStopped(const PluginTransportPosition& transport,
                                            const int numSamples) noexcept {
    jassert(!transport.playing);
    if (numSamples <= 0 || numSamples > controlBuffer.getNumSamples()) return;
    process(nullptr, 0, nullptr, 0, controlBuffer.getArrayOfWritePointers(), 2, numSamples, nullptr,
            {}, transport.samplePosition, false, &transport);
}

void LivePluginRack::addProcessorListener(juce::AudioProcessorListener& listener) noexcept {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin != nullptr) plugin->addListener(&listener);
}

void LivePluginRack::removeProcessorListener(juce::AudioProcessorListener& listener) noexcept {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin != nullptr) plugin->removeListener(&listener);
}

void LivePluginRack::queueParameterValue(const int index, const float value) noexcept {
    auto* queue = parameterQueue.get();
    if (queue == nullptr || index < 0 || static_cast<std::size_t>(index) >= queue->capacity) return;
    const auto offset = static_cast<std::size_t>(index);
    staticStateDirty.store(true, std::memory_order_release);
    const auto normalized = juce::jlimit(0.0f, 1.0f, value);
    queue->values[offset].store(normalized, std::memory_order_release);
    queue->dirtyWords[offset / ParameterQueue::kBitsPerWord].fetch_or(
        ParameterQueue::dirtyBit(offset), std::memory_order_release);
    queue->hasDirty.store(true, std::memory_order_release);
}

bool LivePluginRack::enqueueParameterUpdate(const int index, const float value) noexcept {
    auto* queue = parameterQueue.get();
    if (queue == nullptr || index < 0 || static_cast<std::size_t>(index) >= queue->capacity)
        return false;
    queueParameterValue(index, value);
    return true;
}

std::size_t LivePluginRack::parameterCount() const noexcept {
    return cachedParameterCount.load(std::memory_order_acquire);
}

bool LivePluginRack::hasQueuedParameterChanges() const noexcept {
    auto* queue = parameterQueue.get();
    if (queue == nullptr) return false;
    for (std::size_t word = 0; word < queue->dirtyWordCount; ++word)
        if (queue->dirtyWords[word].load(std::memory_order_acquire) != 0) return true;
    return false;
}

float LivePluginRack::latestParameterValue(const std::size_t offset,
                                           const juce::AudioProcessorParameter& parameter) const {
    const auto* queue = parameterQueue.get();
    if (queue != nullptr && offset < queue->capacity) {
        const auto dirty = queue->dirtyWords[offset / ParameterQueue::kBitsPerWord].load(
            std::memory_order_acquire);
        if ((dirty & ParameterQueue::dirtyBit(offset)) != 0)
            return queue->values[offset].load(std::memory_order_acquire);
    }
    return parameter.getValue();
}

std::vector<float> LivePluginRack::readParameterValues() const {
    const auto* processor = plugin.get();
    if (processor == nullptr) return {};
    const auto& parameters = processor->getParameters();
    std::vector<float> values;
    values.reserve(static_cast<std::size_t>(parameters.size()));
    for (int index = 0; index < parameters.size(); ++index) {
        const auto* parameter = parameters[index];
        values.push_back(parameter != nullptr
                             ? latestParameterValue(static_cast<std::size_t>(index), *parameter)
                             : 0.0f);
    }
    return values;
}

std::vector<float> LivePluginRack::currentParameterValues() const { return readParameterValues(); }

bool LivePluginRack::hasPrograms() const noexcept {
    return cachedProgramCount.load(std::memory_order_acquire) > 0;
}

bool LivePluginRack::allocateParameterQueue(const std::size_t count, juce::String& error) noexcept {
    auto candidate = makeParameterQueue(count);
    if (candidate == nullptr) {
        error = "The plugin parameter change queue could not be allocated.";
        return false;
    }
    parameterQueue = std::move(candidate);
    return true;
}

std::unique_ptr<LivePluginRack::ParameterQueue> LivePluginRack::makeParameterQueue(
    const std::size_t count) noexcept {
    std::unique_ptr<ParameterQueue> candidate(new (std::nothrow) ParameterQueue(count));
    if (candidate == nullptr) return nullptr;
    if (count > 0) {
        candidate->automationRestore = std::unique_ptr<ParameterQueue::Restore[]>(
            new (std::nothrow) ParameterQueue::Restore[count]);
        candidate->values =
            std::unique_ptr<std::atomic<float>[]>(new (std::nothrow) std::atomic<float>[count]);
        candidate->dirtyWords = std::unique_ptr<std::atomic<ParameterQueue::DirtyWord>[]>(new (
            std::nothrow) std::atomic<ParameterQueue::DirtyWord>[candidate->dirtyWordCount] {});
        candidate->notifyWords = std::unique_ptr<std::atomic<ParameterQueue::DirtyWord>[]>(new (
            std::nothrow) std::atomic<ParameterQueue::DirtyWord>[candidate->dirtyWordCount] {});
        candidate->automationPreview = std::unique_ptr<AutomationPreviewValue[]>(
            new (std::nothrow) AutomationPreviewValue[count]);
        if (candidate->automationRestore == nullptr || candidate->values == nullptr ||
            candidate->dirtyWords == nullptr || candidate->notifyWords == nullptr ||
            candidate->automationPreview == nullptr)
            return nullptr;
        for (std::size_t index = 0; index < count; ++index)
            candidate->values[index].store(0.0f, std::memory_order_relaxed);
    }
    return candidate;
}

bool LivePluginRack::syncParameterQueue(const std::size_t count) noexcept {
    if (parameterQueue == nullptr || count <= parameterQueue->capacity) return true;
    auto next = makeParameterQueue(count);
    if (next == nullptr) return false;
    const auto previousCount = parameterQueue->capacity;
    for (std::size_t index = 0; index < previousCount; ++index) {
        next->values[index].store(parameterQueue->values[index].load(std::memory_order_relaxed),
                                  std::memory_order_relaxed);
        next->automationRestore[index] = parameterQueue->automationRestore[index];
        parameterQueue->automationPreview[index].copyStateTo(next->automationPreview[index]);
    }
    for (std::size_t word = 0; word < parameterQueue->dirtyWordCount; ++word) {
        next->dirtyWords[word].store(
            parameterQueue->dirtyWords[word].load(std::memory_order_relaxed),
            std::memory_order_relaxed);
        next->notifyWords[word].store(
            parameterQueue->notifyWords[word].load(std::memory_order_relaxed),
            std::memory_order_relaxed);
    }
    next->hasDirty.store(parameterQueue->hasDirty.load(std::memory_order_relaxed),
                         std::memory_order_relaxed);
    parameterQueue = std::move(next);
    return true;
}

void LivePluginRack::clearQueuedParameters() noexcept {
    if (parameterQueue == nullptr) return;
    parameterQueue->hasDirty.store(false, std::memory_order_release);
    for (std::size_t word = 0; word < parameterQueue->dirtyWordCount; ++word) {
        parameterQueue->dirtyWords[word].store(0, std::memory_order_release);
        parameterQueue->notifyWords[word].store(0, std::memory_order_release);
    }
}

juce::AudioProcessorEditor* LivePluginRack::createEditorIfNeeded(juce::String& error) {
    jassert(juce::MessageManager::getInstance()->isThisTheMessageThread());
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin == nullptr) {
        error = "No VST3 plugin is loaded.";
        return nullptr;
    }
    try {
        if (!plugin->hasEditor()) {
            error = "The loaded VST3 does not provide an editor.";
            return nullptr;
        }
        return plugin->createEditorAndMakeActive();
    } catch (const std::exception& exception) {
        error = "VST3 editor creation raised an exception: " + juce::String(exception.what());
    } catch (...) {
        error = "VST3 editor creation failed with an unknown exception.";
    }
    return nullptr;
}

juce::String LivePluginRack::currentPluginName() const {
    const juce::ScopedLock lock(statusLock);
    return pluginName;
}

std::optional<PluginStateData> LivePluginRack::captureState(juce::String& error) const {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin == nullptr) {
        error = "No VST3 plugin is loaded.";
        return std::nullopt;
    }
    if (staticState &&
        (!staticStateDirty.load(std::memory_order_acquire) || isAutomationActive())) {
        if (!staticParameterValuesLoaded && !isAutomationActive()) {
            try {
                staticState->parameterValues = currentParameterValues();
                staticParameterValuesLoaded = true;
            } catch (...) {
                error = "VST3 parameter state capture failed.";
                return std::nullopt;
            }
        }
        auto result = *staticState;
        result.bypassed = bypassed.load(std::memory_order_acquire);
        result.programIndex = persistedProgramIndexValue;
        return result;
    }
    PluginStateData result;
    try {
        juce::MemoryBlock state;
        plugin->getStateInformation(state);
        if (!state.isEmpty()) result.stateData = std::move(state);
        result.parameterValues = currentParameterValues();
    } catch (const std::exception& exception) {
        error = "VST3 state capture raised an exception: " + juce::String(exception.what());
        return std::nullopt;
    } catch (...) {
        error = "VST3 state capture failed with an unknown exception.";
        return std::nullopt;
    }
    result.bypassed = bypassed.load(std::memory_order_acquire);
    result.programIndex = persistedProgramIndexValue;
    staticState = result;
    staticStateDirty.store(false, std::memory_order_release);
    staticParameterValuesLoaded = true;
    return result;
}

void LivePluginRack::restoreAutomation() noexcept {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    restoreAutomationLocked();
}

void LivePluginRack::restoreAutomationLocked() noexcept {
    auto* queue = parameterQueue.get();
    if (queue != nullptr) {
        for (std::size_t index = 0; index < queue->capacity; ++index) {
            auto& restore = queue->automationRestore[index];
            if (restore.parameter == nullptr) continue;
            restore.parameter->setValue(restore.value);
            restore.parameter = nullptr;
        }
    }
    activeBindings = nullptr;
    activeBindingCount = 0;
    automationActive.store(false, std::memory_order_release);
}

void LivePluginRack::applyAutomation(std::span<PluginParameterAutomation> bindings,
                                     const std::int64_t timelineSample,
                                     const bool playing) noexcept {
    auto* queue = parameterQueue.get();
    if (queue == nullptr) {
        activeBindings = nullptr;
        activeBindingCount = 0;
        return;
    }
    if (!playing || activeBindings != bindings.data() || activeBindingCount != bindings.size()) {
        restoreAutomationLocked();
        activeBindings = bindings.data();
        activeBindingCount = bindings.size();
    }
    if (!playing) return;
    for (auto& binding : bindings) {
        if (binding.parameter == nullptr || binding.parameterIndex >= queue->capacity) continue;
        auto& restore = queue->automationRestore[binding.parameterIndex];
        if (restore.parameter == nullptr)
            restore = {binding.parameter, static_cast<float>(binding.staticValue)};
        auto cursor = binding.lane.cursorAt(timelineSample - binding.inputLatency);
        const auto preview = queue->automationPreview[binding.parameterIndex].current();
        const auto value = preview.value_or(cursor.valueAt(
            timelineSample - binding.inputLatency, static_cast<float>(binding.staticValue)));
        if (binding.parameter->getValue() != value) binding.parameter->setValue(value);
        automationActive.store(true, std::memory_order_release);
    }
}

bool LivePluginRack::consumeHostAppliedParameter(const int index) noexcept {
    auto* queue = parameterQueue.get();
    if (queue == nullptr || index < 0 || static_cast<std::size_t>(index) >= queue->capacity)
        return false;
    const auto offset = static_cast<std::size_t>(index);
    const auto bit = ParameterQueue::dirtyBit(offset);
    auto& word = queue->notifyWords[offset / ParameterQueue::kBitsPerWord];
    return (word.fetch_and(~bit, std::memory_order_acq_rel) & bit) != 0;
}

void LivePluginRack::notifyHostParameterChanges() noexcept {
    std::shared_ptr<juce::AudioProcessor> processor;
    std::vector<juce::AudioProcessorParameter*> notifications;
    {
        const juce::SpinLock::ScopedLockType lock(callbackGuard);
        auto* queue = parameterQueue.get();
        processor = plugin;
        if (queue == nullptr || processor == nullptr) return;
        const auto& parameters = processor->getParameters();
        for (std::size_t word = 0; word < queue->dirtyWordCount; ++word) {
            auto dirty = queue->notifyWords[word].exchange(0, std::memory_order_acq_rel);
            while (dirty != 0) {
                const auto index = word * ParameterQueue::kBitsPerWord +
                                   static_cast<std::size_t>(std::countr_zero(dirty));
                dirty &= dirty - 1;
                if (index >= static_cast<std::size_t>(parameters.size())) continue;
                if (auto* parameter = parameters[static_cast<int>(index)])
                    notifications.push_back(parameter);
            }
        }
    }
    if (notifications.empty()) return;
    const auto previousEdit = hostEditInProgress.exchange(true, std::memory_order_acq_rel);
    for (auto* parameter : notifications) parameter->setValueNotifyingHost(parameter->getValue());
    hostEditInProgress.store(previousEdit, std::memory_order_release);
}

void LivePluginRack::applyQueuedParameterChanges() noexcept {
    auto* processor = plugin.get();
    auto* queue = parameterQueue.get();
    if (processor == nullptr || queue == nullptr) return;
    if (!queue->hasDirty.load(std::memory_order_acquire)) return;
    if (!queue->hasDirty.exchange(false, std::memory_order_acq_rel)) return;
    const auto& parameters = processor->getParameters();
    const auto count = std::min(static_cast<std::size_t>(parameters.size()), queue->capacity);
    for (std::size_t base = 0; base < count; base += ParameterQueue::kBitsPerWord) {
        auto& dirtyWord = queue->dirtyWords[base / ParameterQueue::kBitsPerWord];
        auto dirty = dirtyWord.load(std::memory_order_acquire);
        while (dirty != 0) {
            const auto index = base + static_cast<std::size_t>(std::countr_zero(dirty));
            if (index >= count) break;
            const auto bit = ParameterQueue::dirtyBit(index);
            dirty &= ~bit;
            if ((dirtyWord.fetch_and(~bit, std::memory_order_acq_rel) & bit) != 0) {
                if (auto* parameter = parameters[static_cast<int>(index)]) {
                    queue->notifyWords[index / ParameterQueue::kBitsPerWord].fetch_or(
                        ParameterQueue::dirtyBit(index), std::memory_order_release);
                    parameter->setValue(queue->values[index].load(std::memory_order_acquire));
                }
            }
        }
    }
}

namespace {

juce::String normalizedDisplayText(const juce::String& text) {
    return text.toLowerCase().removeCharacters(" \t\r\n");
}

struct NumericDisplay {
    double value;
    juce::String unit;
};

std::optional<NumericDisplay> parseNumericDisplay(const juce::String& text,
                                                  const juce::String& fallbackUnit = {}) {
    static const std::regex number(R"(^\s*([+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))\s*([^0-9]*)$)");
    std::smatch match;
    const auto input = text.toStdString();
    if (!std::regex_match(input, match, number)) return std::nullopt;
    try {
        const auto value = std::stod(match[1].str());
        if (!std::isfinite(value)) return std::nullopt;
        auto unit = normalizedDisplayText(juce::String(match[2].str()));
        if (unit.isEmpty()) unit = normalizedDisplayText(fallbackUnit);
        return NumericDisplay{value, unit};
    } catch (...) {
        return std::nullopt;
    }
}

std::optional<float> nearestNumericValue(const juce::AudioProcessorParameter& parameter,
                                         const NumericDisplay& requested, juce::String& error) {
    const auto fail = [&error](const juce::String& reason) -> std::optional<float> {
        error = "Plugin display approximation failed: " + reason;
        return std::nullopt;
    };
    const auto read = [&](const float position) -> std::optional<double> {
        try {
            const auto first = parameter.getText(position, 96);
            const auto second = parameter.getText(position, 96);
            if (normalizedDisplayText(first) != normalizedDisplayText(second)) return std::nullopt;
            const auto text = normalizedDisplayText(first);
            const auto label = normalizedDisplayText(parameter.getLabel());
            if (requested.unit == "db" && (label.isEmpty() || label == "db") &&
                (text == "-inf" || text == "-infinity" || text == "-infdb" ||
                 text == "-infinitydb"))
                return -std::numeric_limits<double>::infinity();
            const auto parsed = parseNumericDisplay(first, parameter.getLabel());
            if (!parsed || parsed->unit != requested.unit) return std::nullopt;
            return parsed->value;
        } catch (...) {
            return std::nullopt;
        }
    };
    const auto discrete = parameter.isDiscrete();
    const auto steps = discrete ? parameter.getNumSteps() : 257;
    if (steps < 2 || steps > 4096) return fail("unsupported parameter steps.");
    std::vector<double> samples;
    samples.reserve(static_cast<std::size_t>(steps));
    auto bestPosition = 0.0f;
    auto bestError = std::numeric_limits<double>::infinity();
    const auto consider = [&](const float position, const double value) {
        if (const auto distance = std::abs(value - requested.value); distance < bestError) {
            bestError = distance;
            bestPosition = position;
        }
    };
    for (int i = 0; i < steps; ++i) {
        const auto position = static_cast<float>(i) / static_cast<float>(steps - 1);
        const auto value = read(position);
        if (!value) return fail("display is non-numeric, unstable, or has a different unit.");
        samples.push_back(*value);
        consider(position, *value);
    }
    const auto increasing = samples.back() >= samples.front();
    for (std::size_t i = 1; i < samples.size(); ++i) {
        if ((increasing && samples[i] < samples[i - 1]) ||
            (!increasing && samples[i] > samples[i - 1]))
            return fail("display is not monotonic.");
    }
    if (requested.value < std::min(samples.front(), samples.back()) ||
        requested.value > std::max(samples.front(), samples.back()))
        return fail("requested value is outside the displayed range.");
    if (!discrete) {
        auto low = 0.0f, high = 1.0f;
        auto lowValue = samples.front(), highValue = samples.back();
        for (int i = 0; i < 24; ++i) {
            const auto mid = (low + high) * 0.5f;
            if (mid == low || mid == high) break;
            const auto value = read(mid);
            if (!value) return fail("display is non-numeric, unstable, or has a different unit.");
            if ((increasing && (*value < lowValue || *value > highValue)) ||
                (!increasing && (*value > lowValue || *value < highValue)))
                return fail("display is not monotonic.");
            consider(mid, *value);
            if ((increasing && *value < requested.value) ||
                (!increasing && *value > requested.value)) {
                low = mid;
                lowValue = *value;
            } else {
                high = mid;
                highValue = *value;
            }
        }
    }
    const auto verified = read(bestPosition);
    if (!verified || std::abs(*verified - requested.value) != bestError)
        return fail("display changed during conversion.");
    return bestPosition;
}

bool equivalentDisplayText(const juce::String& input, const juce::String& output,
                           const juce::String& label) {
    if (normalizedDisplayText(input) == normalizedDisplayText(output)) return true;
    static const std::regex number(R"(^\s*([+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+))\s*([^0-9]*)$)");
    std::smatch requested, rendered;
    const auto inputText = input.toStdString(), outputText = output.toStdString();
    if (!std::regex_match(inputText, requested, number) ||
        !std::regex_match(outputText, rendered, number))
        return false;
    const auto unit = normalizedDisplayText(juce::String(requested[2].str()));
    auto renderedUnit = normalizedDisplayText(juce::String(rendered[2].str()));
    if (renderedUnit.isEmpty()) renderedUnit = normalizedDisplayText(label);
    if (unit != renderedUnit) return false;
    const auto displayNumber = rendered[1].str();
    const auto decimal = displayNumber.find('.');
    const auto precision = decimal == std::string::npos ? 0 : displayNumber.size() - decimal - 1;
    const auto tolerance = 0.5 * std::pow(10.0, -static_cast<double>(precision));
    try {
        const auto a = std::stod(requested[1].str()), b = std::stod(displayNumber);
        return std::isfinite(a) && std::isfinite(b) && std::abs(a - b) <= tolerance;
    } catch (...) {
        return false;
    }
}

}  // namespace

std::optional<float> LivePluginRack::parameterValueForText(const int index,
                                                           const juce::String& text,
                                                           const bool nearest,
                                                           juce::String& error) const {
    const auto& parameters = plugin->getParameters();
    if (index < 0 || index >= parameters.size() || parameters[index] == nullptr) {
        error = "Plugin parameter index is out of range.";
        return std::nullopt;
    }
    const auto* parameter = parameters[index];
    const auto requested = nearest ? parseNumericDisplay(text) : std::nullopt;
    if (nearest && !requested) {
        error = "Nearest requires numeric display text.";
        return std::nullopt;
    }
    try {
        const auto value = parameter->getValueForText(text);
        if (text.trim().isNotEmpty() && std::isfinite(value) && value >= 0.0f && value <= 1.0f &&
            equivalentDisplayText(text, parameter->getText(value, 96), parameter->getLabel())) {
            return value;
        }
        if (nearest) return nearestNumericValue(*parameter, *requested, error);
    } catch (...) {
        error = "Plugin display conversion failed.";
        return std::nullopt;
    }
    error = "Plugin cannot convert this display text unambiguously.";
    return std::nullopt;
}

std::optional<float> LivePluginRack::resolveParameterDisplay(const int index,
                                                             const juce::String& text,
                                                             const bool nearest,
                                                             juce::String& error) const {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin == nullptr) {
        error = "No VST3 plugin is loaded.";
        return std::nullopt;
    }
    return parameterValueForText(index, text, nearest, error);
}

std::optional<juce::String> LivePluginRack::parameterDisplayValue(const int index,
                                                                  const float value,
                                                                  juce::String& error) const {
    if (plugin == nullptr || index < 0 || static_cast<std::size_t>(index) >= parameterCount() ||
        !std::isfinite(value) || value < 0.0f || value > 1.0f) {
        error = "Plugin parameter display request is out of range.";
        return std::nullopt;
    }
    const auto& parameters = plugin->getParameters();
    if (index >= parameters.size() || parameters[index] == nullptr) {
        error = "Plugin parameter index is out of range.";
        return std::nullopt;
    }
    try {
        return parameters[index]->getText(value, 96);
    } catch (...) {
        error = "Plugin parameter display conversion failed.";
        return std::nullopt;
    }
}

std::optional<juce::String> LivePluginRack::readParameterDisplayValue(const int index,
                                                                      const float value,
                                                                      juce::String& error) const {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    return parameterDisplayValue(index, value, error);
}

std::optional<PluginParameterReadback> LivePluginRack::parameterReadback(
    const int index, juce::String& error) const {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin == nullptr) {
        error = "Plugin device parameter state is unavailable.";
        return std::nullopt;
    }
    const auto& parameters = plugin->getParameters();
    if (index < 0 || static_cast<std::size_t>(index) >= parameters.size() ||
        parameters[index] == nullptr) {
        error = "Plugin parameter index is out of range.";
        return std::nullopt;
    }
    auto* parameter = parameters[index];
    try {
        const auto value = parameter->getValue();
        return PluginParameterReadback{
            value, parameter->getText(value, 96), parameter->getLabel(), parameter->isDiscrete(),
            parameter->isDiscrete()
                ? static_cast<std::uint32_t>(std::max(0, parameter->getNumSteps()))
                : 0u};
    } catch (...) {
        error = "Plugin parameter readback failed.";
        return std::nullopt;
    }
}

bool LivePluginRack::updateParameterCount() {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin == nullptr) return false;
    const auto count = static_cast<std::size_t>(plugin->getParameters().size());
    cachedParameterCount.store(count, std::memory_order_release);
    return syncParameterQueue(count);
}

void LivePluginRack::refreshPreparedLatencySamples() noexcept {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    const auto* processor = plugin.get();
    if (processor == nullptr) return;
    preparedLatencySamples.store(std::max(0, processor->getLatencySamples()),
                                 std::memory_order_release);
}

PluginRackStatus LivePluginRack::status() const {
    const juce::ScopedLock lock(statusLock);
    return {
        loaded.load(std::memory_order_acquire),
        pluginPath,
        pluginName,
        bypassed.load(std::memory_order_acquire),
        preparedSampleRate.load(std::memory_order_acquire),
        preparedBlockSize.load(std::memory_order_acquire),
        pluginInputChannels.load(std::memory_order_acquire),
        pluginOutputChannels.load(std::memory_order_acquire),
        bypassedBlocks.load(std::memory_order_acquire),
        processedBlocks.load(std::memory_order_acquire),
        transitionBlocks.load(std::memory_order_acquire),
        pendingMidi.droppedEvents(),
        loadCount.load(std::memory_order_acquire),
        destroyCount.load(std::memory_order_acquire),
        {pluginSidechainAvailable.load(std::memory_order_acquire),
         pluginSidechainMono.load(std::memory_order_acquire),
         pluginSidechainStereo.load(std::memory_order_acquire),
         pluginAuxInputChannels.load(std::memory_order_acquire), sidechainUnavailableReason},
    };
}

std::vector<PluginParameterInfo> LivePluginRack::parameters() const {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    std::vector<PluginParameterInfo> result;
    if (plugin == nullptr) return result;
    const auto& parameters = plugin->getParameters();
    result.reserve(static_cast<std::size_t>(parameters.size()));
    std::map<juce::String, int> idCounts;
    for (auto* parameter : parameters) {
        if (const auto* hosted =
                dynamic_cast<const juce::HostedAudioProcessorParameter*>(parameter)) {
            const auto id = hosted->getParameterID();
            if (id.isNotEmpty()) ++idCounts[id];
        }
    }
    for (int index = 0; index < parameters.size(); ++index) {
        auto* parameter = parameters[index];
        if (parameter == nullptr) continue;
        const auto value = parameter->getValue();
        const auto discrete = parameter->isDiscrete();
        const auto steps =
            discrete ? static_cast<std::uint32_t>(std::max(0, parameter->getNumSteps())) : 0u;
        std::optional<juce::String> parameterId;
        if (const auto* hosted =
                dynamic_cast<const juce::HostedAudioProcessorParameter*>(parameter)) {
            const auto id = hosted->getParameterID();
            if (id.isNotEmpty() && idCounts[id] == 1) parameterId = id;
        }
        PluginParameterInfo info{index,
                                 parameterId,
                                 parameter->getName(96),
                                 value,
                                 parameter->getDefaultValue(),
                                 parameter->isAutomatable(),
                                 parameter->getText(value, 96),
                                 parameter->getLabel(),
                                 discrete,
                                 steps,
                                 {}};
        if (steps >= 2 && steps <= 256) {
            info.choices.reserve(steps);
            for (std::uint32_t choice = 0; choice < steps; ++choice) {
                const auto normalized = static_cast<float>(choice) / static_cast<float>(steps - 1);
                info.choices.push_back({normalized, parameter->getText(normalized, 96)});
            }
        }
        result.push_back(std::move(info));
    }
    return result;
}

std::optional<PluginParameterAutomation> LivePluginRack::bindAutomation(
    const juce::String& parameterId, AutomationRuntime lane, const PluginStateSpec& state,
    const bool stepped, AutomationBindingFailure& failure, juce::String& error) {
    failure = AutomationBindingFailure::invalidParameter;
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin == nullptr) {
        error = "automation device is unavailable";
        return std::nullopt;
    }
    const auto& parameters = plugin->getParameters();
    juce::AudioProcessorParameter* resolved = nullptr;
    std::size_t index = 0;
    for (int parameterIndex = 0; parameterIndex < parameters.size(); ++parameterIndex) {
        auto* parameter = parameters[parameterIndex];
        const auto* hosted = dynamic_cast<const juce::HostedAudioProcessorParameter*>(parameter);
        if (hosted == nullptr || hosted->getParameterID() != parameterId) continue;
        if (resolved != nullptr) {
            failure = AutomationBindingFailure::laneUnavailable;
            error = "automation parameter ID is ambiguous: " + parameterId;
            return std::nullopt;
        }
        resolved = parameter;
        index = static_cast<std::size_t>(parameterIndex);
    }
    if (resolved == nullptr) {
        failure = AutomationBindingFailure::laneUnavailable;
        error = "automation parameter ID is not present: " + parameterId;
        return std::nullopt;
    }
    if (!resolved->isAutomatable() || (resolved->isDiscrete() && !stepped)) {
        failure = AutomationBindingFailure::laneUnavailable;
        error = "automation parameter is not automatable with this interpolation: " + parameterId;
        return std::nullopt;
    }
    auto staticValue = resolved->getDefaultValue();
    if (index < state.parameterValues.size())
        staticValue = state.parameterValues[index];
    else if (state.stateFilePath.has_value() && state.stateFilePath->isNotEmpty()) {
        error = "automation static parameter state is unavailable: " + parameterId;
        return std::nullopt;
    }
    if (!std::isfinite(staticValue) || staticValue < 0.0f || staticValue > 1.0f) {
        error = "automation static parameter state is invalid: " + parameterId;
        return std::nullopt;
    }
    if (parameterQueue == nullptr || index >= parameterQueue->capacity) {
        failure = AutomationBindingFailure::unavailableStorage;
        error = "automation parameter storage requires device reprepare";
        return std::nullopt;
    }
    return PluginParameterAutomation{nullptr, index, static_cast<double>(staticValue), resolved,
                                     std::move(lane)};
}

bool LivePluginRack::setAutomationPreview(const juce::String& parameterId,
                                          const std::uint64_t previewToken,
                                          const std::optional<float> value, juce::String& error) {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    if (plugin == nullptr || parameterQueue == nullptr) {
        error = "automation device is unavailable";
        return false;
    }
    const auto& parameters = plugin->getParameters();
    std::optional<std::size_t> resolvedIndex;
    for (int index = 0; index < parameters.size(); ++index) {
        const auto* hosted =
            dynamic_cast<const juce::HostedAudioProcessorParameter*>(parameters[index]);
        if (hosted == nullptr || hosted->getParameterID() != parameterId) continue;
        if (resolvedIndex.has_value()) {
            error = "automation parameter ID is ambiguous: " + parameterId;
            return false;
        }
        resolvedIndex = static_cast<std::size_t>(index);
    }
    if (!resolvedIndex || *resolvedIndex >= parameterQueue->capacity) {
        error = "automation parameter ID is not present: " + parameterId;
        return false;
    }
    auto& preview = parameterQueue->automationPreview[*resolvedIndex];
    if (value.has_value()) {
        if (!std::isfinite(*value) || *value < 0.0f || *value > 1.0f) {
            error = "automation preview value must be between 0 and 1";
            return false;
        }
        preview.set(previewToken, *value);
    } else {
        preview.clear(previewToken);
    }
    return true;
}

PluginProgramStatus LivePluginRack::programStatus() const {
    const juce::SpinLock::ScopedLockType lock(callbackGuard);
    PluginProgramStatus result;
    if (plugin == nullptr) return result;
    try {
        const auto programCount = plugin->getNumPrograms();
        result.names.reserve(static_cast<std::size_t>(std::max(0, programCount)));
        for (int index = 0; index < programCount; ++index)
            result.names.push_back(plugin->getProgramName(index));
        const auto currentIndex = plugin->getCurrentProgram();
        result.currentIndex = currentIndex >= 0 && currentIndex < programCount ? currentIndex : -1;
    } catch (const std::exception& exception) {
        result = {};
        result.error = "VST3 program enumeration failed: " + juce::String(exception.what());
    } catch (...) {
        result = {};
        result.error = "VST3 program enumeration failed.";
    }
    return result;
}

bool LivePluginRack::hasEditor() const noexcept {
    return cachedHasEditor.load(std::memory_order_acquire);
}

}  // namespace riffra
