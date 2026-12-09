#include "PluginChain.h"

#include <algorithm>
#include <functional>
#include <limits>

namespace riffra {

bool PluginChainAlignment::prepare(const std::vector<juce::String>& deviceIds,
                                   const std::vector<std::pair<juce::String, int>>& requestedDelays,
                                   const int blockSize, juce::String& error) {
    if (blockSize <= 0) {
        error = "Plugin Chain alignment requires a positive block size.";
        return false;
    }
    delays.clear();
    deviceDelayIndices.assign(deviceIds.size(), -1);
    totalDelaySamples = 0;
    for (const auto& [deviceId, samples] : requestedDelays) {
        if (samples <= 0) continue;
        const auto device = std::find(deviceIds.begin(), deviceIds.end(), deviceId);
        if (device == deviceIds.end()) {
            error = "Plugin Chain main input delay references an unknown device.";
            return false;
        }
        if (samples >= std::numeric_limits<int>::max() - totalDelaySamples) {
            error = "Plugin Chain main input delay exceeds the supported buffer size.";
            return false;
        }
        Delay delay;
        delay.deviceId = deviceId;
        delay.samples = samples;
        delay.ring.setSize(2, samples, false, true, false);
        delay.ring.clear();
        totalDelaySamples += samples;
        deviceDelayIndices[static_cast<std::size_t>(device - deviceIds.begin())] =
            static_cast<int>(delays.size());
        delays.push_back(std::move(delay));
    }
    if (!delays.empty()) delayedInputBuffer.setSize(2, blockSize, false, true, false);
    return true;
}

void PluginChainAlignment::reset() noexcept {
    for (auto& delay : delays) {
        delay.ring.clear();
        delay.position = 0;
    }
}

int PluginChainAlignment::delaySamples(const juce::String& deviceId) const noexcept {
    const auto found = std::find_if(delays.begin(), delays.end(),
                                    [&](const Delay& delay) { return delay.deviceId == deviceId; });
    return found != delays.end() ? found->samples : 0;
}

const float* const* PluginChainAlignment::delayedDeviceInput(const std::size_t deviceIndex,
                                                             const float* const* channels,
                                                             const int channelCount,
                                                             const int sampleCount) noexcept {
    if (deviceIndex >= deviceDelayIndices.size()) return nullptr;
    const auto delayIndex = deviceDelayIndices[deviceIndex];
    if (delayIndex < 0) return nullptr;
    auto& delay = delays[static_cast<std::size_t>(delayIndex)];
    const auto ringSize = delay.ring.getNumSamples();
    auto time = delay.position;
    for (int offset = 0; offset < sampleCount;) {
        const auto count = std::min(sampleCount - offset, ringSize - time);
        for (int channel = 0; channel < 2; ++channel) {
            const auto* const input = channels[channelCount > 1 ? channel : 0] + offset;
            auto* const ring = delay.ring.getWritePointer(channel, time);
            auto* const delayed = delayedInputBuffer.getWritePointer(channel, offset);
            // The slot read here holds the sample from one delay length ago.
            juce::FloatVectorOperations::copy(delayed, ring, count);
            juce::FloatVectorOperations::copy(ring, input, count);
        }
        time += count;
        if (time >= ringSize) time = 0;
        offset += count;
    }
    delay.position = time;
    return delayedInputBuffer.getArrayOfReadPointers();
}

bool PluginChain::load(const std::vector<PluginDeviceSpec>& values,
                       const std::vector<SidechainSendSpec>& sidechainSends,
                       const double sampleRate, const int blockSize,
                       const PluginProcessingMode mode, juce::String& error,
                       const juce::String& runtimeRole, const DeviceLoadObserver& observer,
                       const PluginStepDispatch& pluginSteps,
                       const CancellationToken* cancellation) {
    std::vector<juce::String> deviceIds;
    deviceIds.reserve(values.size());
    for (const auto& value : values) deviceIds.push_back(value.id);
    const auto targets = enabledSidechainTargets(deviceIds, sidechainSends);
    std::vector<Device> candidate;
    std::vector<juce::String> configuredTargets;
    const auto isCancelled = [cancellation] {
        return cancellation != nullptr && cancellation->cancelled();
    };
    // A partial candidate is destroyed through the same dispatch as the loads,
    // so a failed or cancelled step never leaves plugin instances to be
    // released from another thread.
    const auto discardCandidate = [&candidate, &pluginSteps] {
        if (candidate.empty()) return;
        runPluginStep(pluginSteps, [&candidate] { candidate.clear(); });
    };
    for (const auto& value : values) {
        if (isCancelled()) {
            error = kLoadCancelledMessage;
            discardCandidate();
            return false;
        }
        const auto& id = value.id;
        const auto& path = value.path;
        if (id.isEmpty() || path.isEmpty()) {
            error = "Plugin Chain devices require an id and path.";
            discardCandidate();
            return false;
        }
        const auto sidechain = std::find(targets.begin(), targets.end(), id) != targets.end();
        const PluginLoadObserver report = [&](LoadPhase phase) {
            if (observer) observer(id, path, phase);
        };
        std::unique_ptr<PluginRack> rack;
        juce::String failure;
        auto stepCancelled = false;
        runPluginStep(pluginSteps, [&] {
            auto loaded = std::make_unique<PluginRack>();
            if (const auto loadError =
                    loaded->load(path, id, sampleRate, blockSize, mode, sidechain, report)) {
                failure = runtimeRole + " device " + id + " failed at " + loadError->scope + ": " +
                          loadError->message;
                return;
            }
            if (isCancelled()) {
                stepCancelled = true;
                return;
            }
            if (!loaded->applyPersistedState(value.state, failure, report)) {
                const auto stateError = failure;
                failure = runtimeRole + " device " + id + " failed at stateApply: " + stateError;
                return;
            }
            rack = std::move(loaded);
        });
        if (stepCancelled) {
            error = kLoadCancelledMessage;
            discardCandidate();
            return false;
        }
        if (rack == nullptr) {
            error = failure;
            discardCandidate();
            return false;
        }
        const auto capability = rack->status().sidechain;
        Device device{id, std::move(rack), {}};
        device.sidechainCapable = capability.mono || capability.stereo;
        if (sidechain && (capability.mono || capability.stereo) && capability.channels > 0) {
            prepareSidechainInput(device, blockSize);
            configuredTargets.push_back(id);
        }
        candidate.push_back(std::move(device));
        report(LoadPhase::deviceReady);
    }
    if (isCancelled()) {
        error = kLoadCancelledMessage;
        discardCandidate();
        return false;
    }
    std::sort(configuredTargets.begin(), configuredTargets.end());
    configuredTargets.erase(std::unique(configuredTargets.begin(), configuredTargets.end()),
                            configuredTargets.end());
    devices = std::move(candidate);
    sidechainTargets = std::move(configuredTargets);
    prepareBuffers(blockSize);
    return true;
}

std::vector<juce::String> PluginChain::enabledSidechainTargets(
    const std::vector<juce::String>& deviceIds,
    const std::vector<SidechainSendSpec>& sidechainSends) {
    std::vector<juce::String> targets;
    targets.reserve(sidechainSends.size());
    for (const auto& send : sidechainSends)
        if (send.enabled &&
            std::find(deviceIds.begin(), deviceIds.end(), send.targetDeviceId) != deviceIds.end())
            targets.push_back(send.targetDeviceId);
    std::sort(targets.begin(), targets.end());
    targets.erase(std::unique(targets.begin(), targets.end()), targets.end());
    return targets;
}

bool PluginChain::usesSameSidechainTargets(
    const std::vector<SidechainSendSpec>& sidechainSends) const noexcept {
    std::vector<juce::String> capableDeviceIds;
    capableDeviceIds.reserve(devices.size());
    for (const auto& device : devices)
        if (device.sidechainCapable) capableDeviceIds.push_back(device.id);
    return enabledSidechainTargets(capableDeviceIds, sidechainSends) == sidechainTargets;
}

void PluginChain::prepareSidechainInput(Device& device, const int blockSize) noexcept {
    device.sidechainBuffer.setSize(2, std::max(1, blockSize), false, true, false);
}

void PluginChain::prepareBuffers(const int blockSize) noexcept {
    scratchBuffer.setSize(2, std::max(1, blockSize), false, true, false);
}

juce::AudioBuffer<float>* PluginChain::sidechainBuffer(const juce::String& deviceId) noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(),
                                    [&](const Device& device) { return device.id == deviceId; });
    return found != devices.end() && found->sidechainBuffer.getNumChannels() > 0
               ? &found->sidechainBuffer
               : nullptr;
}

const juce::AudioBuffer<float>* PluginChain::sidechainBuffer(
    const juce::String& deviceId) const noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(),
                                    [&](const Device& device) { return device.id == deviceId; });
    return found != devices.end() && found->sidechainBuffer.getNumChannels() > 0
               ? &found->sidechainBuffer
               : nullptr;
}

void PluginChain::clearSidechainBuffers() noexcept {
    for (auto& device : devices) device.sidechainBuffer.clear();
}

void PluginChain::resetSidechainState() noexcept {
    for (auto& device : devices) device.sidechainBuffer.clear();
}

void PluginChain::reset() noexcept {
    for (auto& device : devices) device.rack->reset();
}

void PluginChain::release() noexcept {
    for (auto& device : devices) device.rack->release();
}

void PluginChain::clear() noexcept {
    devices.clear();
    sidechainTargets.clear();
}

void PluginChain::allNotesOff() noexcept {
    for (auto& device : devices) device.rack->allNotesOff();
}

void PluginChain::notifyTransportStopped(const PluginTransportPosition& transport,
                                         const int numSamples) noexcept {
    for (auto& device : devices) device.rack->notifyTransportStopped(transport, numSamples);
}

void PluginChain::process(const float* const* inputChannels, const int inputChannelCount,
                          float* const* outputChannels, const int outputChannelCount,
                          const int sampleCount, const juce::MidiBuffer* midi,
                          std::span<PluginParameterAutomation> automation,
                          const std::int64_t timelineSample, const bool playing,
                          PluginChainAlignment* inputAlignment,
                          const PluginTransportPosition* transport) noexcept {
    if (devices.empty()) {
        for (int channel = 0; channel < outputChannelCount; ++channel) {
            if (outputChannels[channel] == nullptr) continue;
            const auto source = inputChannelCount > 0
                                    ? inputChannels[std::min(channel, inputChannelCount - 1)]
                                    : nullptr;
            if (source != nullptr)
                juce::FloatVectorOperations::copy(outputChannels[channel], source, sampleCount);
            else
                juce::FloatVectorOperations::clear(outputChannels[channel], sampleCount);
        }
        return;
    }
    auto* const* const scratchChannels = scratchBuffer.getArrayOfWritePointers();
    const auto scratchChannelCount = scratchBuffer.getNumChannels();
    const auto alignInputs = inputAlignment != nullptr && inputAlignment->hasDelays();
    for (std::size_t index = 0; index < devices.size(); ++index) {
        const auto last = index + 1 == devices.size();
        auto& device = devices[index];
        auto* const* targetChannels = last ? outputChannels : scratchChannels;
        const auto targetCount = last ? outputChannelCount : scratchChannelCount;
        auto deviceAutomation = std::span<PluginParameterAutomation>{};
        if (!automation.empty()) {
            const auto first = std::lower_bound(
                automation.begin(), automation.end(), device.rack.get(),
                [](const PluginParameterAutomation& binding, const PluginRack* rack) {
                    return std::less<const PluginRack*>{}(binding.rack, rack);
                });
            auto lastBinding = first;
            while (lastBinding != automation.end() && lastBinding->rack == device.rack.get())
                ++lastBinding;
            deviceAutomation = std::span<PluginParameterAutomation>(
                first, static_cast<std::size_t>(std::distance(first, lastBinding)));
        }
        const auto auxChannelCount = device.sidechainBuffer.getNumChannels();
        const auto* const* auxChannels =
            auxChannelCount > 0 ? device.sidechainBuffer.getArrayOfReadPointers() : nullptr;
        const auto* const* deviceInput = index == 0 ? inputChannels : scratchChannels;
        auto deviceInputCount = index == 0 ? inputChannelCount : scratchChannelCount;
        if (alignInputs && deviceInputCount > 0) {
            if (const auto* delayed = inputAlignment->delayedDeviceInput(
                    index, deviceInput, deviceInputCount, sampleCount)) {
                deviceInput = delayed;
                deviceInputCount = 2;
            }
        }
        device.rack->process(deviceInput, deviceInputCount, auxChannels, auxChannelCount,
                             targetChannels, targetCount, sampleCount, index == 0 ? midi : nullptr,
                             deviceAutomation, timelineSample, playing, transport);
    }
}

bool PluginChain::setBypassed(const juce::String& deviceId, const bool bypassed) noexcept {
    auto* rack = findDevice(deviceId);
    if (rack == nullptr) return false;
    rack->setBypassed(bypassed);
    return true;
}

bool PluginChain::setParameter(const juce::String& deviceId, const int parameterIndex,
                               const float value, juce::String& error) noexcept {
    auto* rack = findDevice(deviceId);
    if (rack == nullptr) {
        error = "Plugin Chain device was not found.";
        return false;
    }
    return rack->setParameter(parameterIndex, value, error);
}

std::optional<PluginStateSpec> PluginChain::persistedState(const juce::String& deviceId,
                                                           juce::String& error) const {
    const auto* rack = findDevice(deviceId);
    if (rack == nullptr) {
        error = "Plugin Chain device was not found.";
        return std::nullopt;
    }
    return rack->persistedState(error);
}

int PluginChain::latencySamples() const noexcept {
    std::int64_t total = 0;
    for (const auto& device : devices) total += std::max(0, device.rack->latencySamples());
    return static_cast<int>(std::min<std::int64_t>(total, std::numeric_limits<int>::max()));
}

int PluginChain::tailSamples() const noexcept {
    std::int64_t total = 0;
    for (const auto& device : devices) total += std::max(0, device.rack->tailSamples());
    return static_cast<int>(std::min<std::int64_t>(total, std::numeric_limits<int>::max()));
}

int PluginChain::size() const noexcept { return static_cast<int>(devices.size()); }

bool PluginChain::hasPendingActivity() const noexcept {
    for (const auto& device : devices)
        if (device.rack->hasPendingActivity()) return true;
    return false;
}

PluginRack* PluginChain::findDevice(const juce::String& deviceId) noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(),
                                    [&](const Device& device) { return device.id == deviceId; });
    return found != devices.end() ? found->rack.get() : nullptr;
}

const PluginRack* PluginChain::findDevice(const juce::String& deviceId) const noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(),
                                    [&](const Device& device) { return device.id == deviceId; });
    return found != devices.end() ? found->rack.get() : nullptr;
}

}  // namespace riffra
