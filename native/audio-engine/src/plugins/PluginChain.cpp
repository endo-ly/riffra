#include "PluginChain.h"

#include <algorithm>
#include <cmath>
#include <functional>
#include <limits>
#include <variant>

#include "BuildingPluginRack.h"
#include "PluginRackHelpers.h"
#include "effects/InternalEffectRuntime.h"

namespace riffra {

namespace {

void copyToTap(juce::AudioBuffer<float>& tap, const float* const* channels, const int channelCount,
               const int sampleCount) noexcept {
    for (int channel = 0; channel < tap.getNumChannels(); ++channel)
        juce::FloatVectorOperations::copy(tap.getWritePointer(channel),
                                          channels[std::min(channel, channelCount - 1)],
                                          sampleCount);
}

}  // namespace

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

bool PluginChain::samePluginSource(const Vst3EffectSpec& left,
                                   const Vst3EffectSpec& right) noexcept {
    return left.path == right.path && left.pluginIdentifier == right.pluginIdentifier;
}

std::optional<PluginChain::ReusablePlugin> PluginChain::findReusablePlugin(
    const PluginChain& previous, const Vst3EffectSpec& spec, const double sampleRate,
    const int blockSize) {
    if (previous.preparedSampleRate != sampleRate || previous.preparedBlockSize != blockSize)
        return std::nullopt;
    for (const auto& device : previous.devices) {
        const auto* existing = std::get_if<Vst3EffectSpec>(&device.spec);
        if (existing == nullptr || existing->id != spec.id) continue;
        if (!samePluginSource(*existing, spec)) return std::nullopt;
        auto runtime = std::dynamic_pointer_cast<Vst3EffectRuntime>(device.effect);
        if (runtime == nullptr || runtime->sharedRack() == nullptr) return std::nullopt;
        const auto rack = runtime->sharedRack();
        return ReusablePlugin{rack, classifyPluginReuse(*rack, spec.state)};
    }
    return std::nullopt;
}

bool PluginChain::reusesDevice(const PluginChain& previous, const EffectDeviceSpec& device,
                               const double sampleRate, const int blockSize) noexcept {
    if (const auto* plugin = std::get_if<Vst3EffectSpec>(&device)) {
        const auto candidate = findReusablePlugin(previous, *plugin, sampleRate, blockSize);
        return candidate.has_value() && candidate->branch.has_value();
    }
    const auto* native = std::get_if<NativeEffectSpec>(&device);
    if (native == nullptr) return false;
    if (previous.preparedSampleRate != sampleRate || previous.preparedBlockSize != blockSize)
        return false;
    for (const auto& existingDevice : previous.devices) {
        const auto* existing = std::get_if<NativeEffectSpec>(&existingDevice.spec);
        if (existing == nullptr || existing->id != native->id) continue;
        const auto runtime =
            std::dynamic_pointer_cast<InternalEffectRuntime>(existingDevice.effect);
        return existing->effectType == native->effectType && runtime != nullptr &&
               runtime->matches(native->effectType);
    }
    return false;
}

std::shared_ptr<InternalEffectRuntime> PluginChain::adoptableInternalEffect(
    const Reuse& reuse, const NativeEffectSpec& spec) {
    if (reuse.previous == nullptr) return nullptr;
    for (const auto& device : reuse.previous->devices) {
        const auto* previous = std::get_if<NativeEffectSpec>(&device.spec);
        if (previous == nullptr || previous->id != spec.id) continue;
        auto runtime = std::dynamic_pointer_cast<InternalEffectRuntime>(device.effect);
        return runtime != nullptr && runtime->matches(spec.effectType) ? runtime : nullptr;
    }
    return nullptr;
}

bool PluginChain::load(const std::vector<EffectDeviceSpec>& values,
                       const std::vector<SidechainSendSpec>& sidechainSends,
                       const double sampleRate, const int blockSize,
                       const PluginProcessingMode mode, juce::String& error,
                       const juce::String& runtimeRole, const DeviceLoadObserver& observer,
                       const PluginStepDispatch& pluginSteps, const CancellationToken* cancellation,
                       const Reuse& reuse) {
    if (!(sampleRate > 0.0) || blockSize <= 0) {
        error = "Plugin Chain requires an active audio format.";
        return false;
    }
    std::vector<juce::String> deviceIds;
    deviceIds.reserve(values.size());
    for (const auto& value : values) deviceIds.push_back(effectDeviceId(value));
    const auto targets = enabledSidechainTargets(deviceIds, sidechainSends);
    std::vector<Device> candidate;
    candidate.reserve(values.size());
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
        const auto& id = effectDeviceId(value);
        if (id.isEmpty()) {
            error = "Plugin Chain devices require an id.";
            discardCandidate();
            return false;
        }
        const auto sidechain = std::find(targets.begin(), targets.end(), id) != targets.end();
        Device device;
        device.spec = value;
        if (const auto* plugin = std::get_if<Vst3EffectSpec>(&value)) {
            const auto& path = plugin->path;
            if (path.isEmpty()) {
                error = "Plugin Chain devices require a path.";
                discardCandidate();
                return false;
            }
            const PluginLoadObserver report = [&](LoadPhase phase) {
                if (observer) observer(id, path, phase);
            };
            std::shared_ptr<Vst3EffectRuntime> runtime;
            auto existing = reuse.previous != nullptr ? findReusablePlugin(*reuse.previous, *plugin,
                                                                           sampleRate, blockSize)
                                                      : std::nullopt;
            if (existing.has_value() && existing->branch.has_value()) {
                existing->rack->refreshPreparedLatencySamples();
                device.pendingReuse = PendingPluginReuse{*existing->branch, plugin->state};
                runtime = std::make_shared<Vst3EffectRuntime>(std::move(existing->rack), id);
            }
            if (runtime == nullptr) {
                std::shared_ptr<LivePluginRack> rack;
                juce::String failure;
                auto stepCancelled = false;
                runPluginStep(pluginSteps, [&] {
                    PluginLoadRequest request;
                    request.path = path;
                    request.deviceId = id;
                    request.pluginIdentifier = plugin->pluginIdentifier;
                    request.mode = mode;
                    request.sidechainInput = sidechain;
                    request.observer = report;
                    auto building =
                        BuildingPluginRack::load(request, sampleRate, blockSize, failure);
                    if (!building.has_value()) {
                        failure = runtimeRole + " device " + id + " failed at " + failure;
                        return;
                    }
                    if (isCancelled()) {
                        stepCancelled = true;
                        return;
                    }
                    const auto replaced = existing.has_value()
                                              ? std::optional{ReplacedPluginRack{
                                                    existing->rack->persistedProgramIndex()}}
                                              : std::nullopt;
                    if (!applyBuildingPluginState(*building, plugin->state, replaced, failure)) {
                        failure =
                            runtimeRole + " device " + id + " failed at stateApply: " + failure;
                        return;
                    }
                    rack = std::move(*building).publish();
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
                runtime = std::make_shared<Vst3EffectRuntime>(std::move(rack), id);
            }
            device.effect = std::move(runtime);
            device.sidechain = device.effect->sidechainCapability();
        } else {
            const auto* native = std::get_if<NativeEffectSpec>(&value);
            std::shared_ptr<InternalEffectRuntime> runtime =
                adoptableInternalEffect(reuse, *native);
            const auto adopted = runtime != nullptr;
            if (!adopted) {
                juce::String detail;
                runtime = InternalEffectRuntime::create(*native, sampleRate, blockSize, detail);
                if (runtime == nullptr) {
                    error = runtimeRole + " device " + id + " failed at nativePrepare: " + detail;
                    discardCandidate();
                    return false;
                }
            }
            device.effect = std::move(runtime);
            device.sidechain = device.effect->sidechainCapability();
        }
        if (sidechain && device.sidechain.channels > 0) {
            prepareSidechainInput(device, blockSize);
            configuredTargets.push_back(id);
        }
        candidate.push_back(std::move(device));
        if (observer) observer(id, effectDeviceDiagnosticPath(value), LoadPhase::deviceReady);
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
    preparedSampleRate = sampleRate;
    preparedBlockSize = blockSize;
    prepareBuffers(blockSize);
    return true;
}

bool PluginChain::adopt(const std::vector<EffectDeviceSpec>& values) {
    if (values.size() != devices.size()) return false;
    // Validate the whole projection before mutating any prepared instance.
    for (std::size_t index = 0; index < devices.size(); ++index) {
        const auto& current = devices[index].spec;
        const auto& next = values[index];
        if (effectDeviceId(current) != effectDeviceId(next)) return false;
        if (const auto* plugin = std::get_if<Vst3EffectSpec>(&next)) {
            const auto* hosted = std::get_if<Vst3EffectSpec>(&current);
            if (hosted == nullptr || !samePluginSource(*hosted, *plugin)) return false;
        } else {
            const auto* native = std::get_if<NativeEffectSpec>(&next);
            const auto* hosted = std::get_if<NativeEffectSpec>(&current);
            if (native == nullptr || hosted == nullptr ||
                !(hosted->effectType == native->effectType))
                return false;
            if (dynamic_cast<InternalEffectRuntime*>(devices[index].effect.get()) == nullptr)
                return false;
        }
    }
    // The chain belongs to the snapshot being prepared, so its projection can
    // be updated in place. Keeping the Device objects in place preserves the
    // sidechain buffer addresses referenced by the prepared mixer routes.
    for (std::size_t index = 0; index < values.size(); ++index) {
        const auto& spec = values[index];
        auto& device = devices[index];
        if (const auto* plugin = std::get_if<Vst3EffectSpec>(&spec)) {
            if (device.pendingReuse.has_value()) {
                applyPluginReuse(*device.effect->vst3(), *device.pendingReuse);
                device.pendingReuse.reset();
            } else {
                device.effect->setBypassed(plugin->state.bypassed);
            }
        } else {
            static_cast<InternalEffectRuntime*>(device.effect.get())
                ->applyProjection(std::get<NativeEffectSpec>(spec));
        }
        device.spec = spec;
    }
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
        if (device.sidechain.mono || device.sidechain.stereo)
            capableDeviceIds.push_back(effectDeviceId(device.spec));
    return enabledSidechainTargets(capableDeviceIds, sidechainSends) == sidechainTargets;
}

void PluginChain::prepareSidechainInput(Device& device, const int blockSize) noexcept {
    device.sidechainBuffer.setSize(2, std::max(1, blockSize), false, true, false);
}

void PluginChain::prepareBuffers(const int blockSize) noexcept {
    scratchBuffer.setSize(2, std::max(1, blockSize), false, true, false);
}

juce::AudioBuffer<float>* PluginChain::sidechainBuffer(const juce::String& deviceId) noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(), [&](const Device& device) {
        return effectDeviceId(device.spec) == deviceId;
    });
    return found != devices.end() && found->sidechainBuffer.getNumChannels() > 0
               ? &found->sidechainBuffer
               : nullptr;
}

const juce::AudioBuffer<float>* PluginChain::sidechainBuffer(
    const juce::String& deviceId) const noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(), [&](const Device& device) {
        return effectDeviceId(device.spec) == deviceId;
    });
    return found != devices.end() && found->sidechainBuffer.getNumChannels() > 0
               ? &found->sidechainBuffer
               : nullptr;
}

const juce::AudioBuffer<float>* PluginChain::prepareTap(const juce::String& deviceId,
                                                        const PluginChainTapPoint point,
                                                        const int blockSize) {
    const auto found = std::find_if(devices.begin(), devices.end(), [&](const Device& device) {
        return effectDeviceId(device.spec) == deviceId;
    });
    if (found == devices.end()) return nullptr;
    auto& tap = point == PluginChainTapPoint::input ? found->inputTap : found->outputTap;
    if (tap == nullptr) {
        tap = std::make_unique<juce::AudioBuffer<float>>(2, blockSize);
        tap->clear();
    }
    return tap.get();
}

void PluginChain::clearSidechainBuffers() noexcept {
    for (auto& device : devices) device.sidechainBuffer.clear();
}

void PluginChain::resetSidechainState() noexcept {
    for (auto& device : devices) device.sidechainBuffer.clear();
}

void PluginChain::reset() noexcept {
    for (auto& device : devices) device.effect->reset();
}

void PluginChain::allNotesOff() noexcept {
    for (auto& device : devices) device.effect->allNotesOff();
}

void PluginChain::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    for (auto& device : devices) {
        if (device.inputTap != nullptr) device.inputTap->clear(0, numSamples);
        if (device.outputTap != nullptr) device.outputTap->clear(0, numSamples);
        if (device.effect->isInternal()) device.effect->advanceSilence(numSamples);
    }
}

void PluginChain::notifyTransportStopped(const PluginTransportPosition& transport,
                                         const int numSamples) noexcept {
    for (auto& device : devices)
        if (auto* rack = device.effect->vst3()) rack->notifyTransportStopped(transport, numSamples);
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
                automation.begin(), automation.end(), device.effect.get(),
                [](const PluginParameterAutomation& binding, const EffectRuntime* runtime) {
                    return std::less<const EffectRuntime*>{}(binding.effect, runtime);
                });
            auto lastBinding = first;
            while (lastBinding != automation.end() && lastBinding->effect == device.effect.get())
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
        if (device.inputTap != nullptr)
            copyToTap(*device.inputTap, deviceInput, deviceInputCount, sampleCount);
        device.effect->process(deviceInput, deviceInputCount, auxChannels, auxChannelCount,
                               targetChannels, targetCount, sampleCount,
                               index == 0 ? midi : nullptr, deviceAutomation, timelineSample,
                               playing, transport);
        if (device.outputTap != nullptr)
            copyToTap(*device.outputTap, targetChannels, targetCount, sampleCount);
    }
}

int PluginChain::latencySamples() const noexcept {
    std::int64_t total = 0;
    for (const auto& device : devices) total += std::max(0, device.effect->latencySamples());
    return static_cast<int>(std::min<std::int64_t>(total, std::numeric_limits<int>::max()));
}

std::int64_t PluginChain::inputLatencySamples(
    const juce::String& deviceId, const PluginChainAlignment& alignment) const noexcept {
    std::int64_t total = 0;
    for (const auto& device : devices) {
        const auto& id = effectDeviceId(device.spec);
        total += alignment.delaySamples(id);
        if (id == deviceId) break;
        total += std::max(0, device.effect->latencySamples());
    }
    return total;
}

int PluginChain::tailSamples() const noexcept {
    std::int64_t total = 0;
    for (const auto& device : devices) total += std::max(0, device.effect->tailSamples());
    return static_cast<int>(std::min<std::int64_t>(total, std::numeric_limits<int>::max()));
}

int PluginChain::size() const noexcept { return static_cast<int>(devices.size()); }

bool PluginChain::hasActiveSidechainInput(const int sampleCount,
                                          const float silencePeak) const noexcept {
    if (sidechainTargets.empty() || sampleCount <= 0) return false;
    for (const auto& device : devices) {
        const auto channels = std::min(2, device.sidechainBuffer.getNumChannels());
        if (channels <= 0) continue;
        const auto count = std::min(sampleCount, device.sidechainBuffer.getNumSamples());
        if (count <= 0) continue;
        for (int channel = 0; channel < channels; ++channel) {
            const auto range = juce::FloatVectorOperations::findMinAndMax(
                device.sidechainBuffer.getReadPointer(channel), count);
            if (std::max(-range.getStart(), range.getEnd()) > silencePeak) return true;
        }
    }
    return false;
}

bool PluginChain::hasPendingActivity() const noexcept {
    for (const auto& device : devices)
        if (device.effect->hasPendingActivity()) return true;
    return false;
}

EffectRuntime* PluginChain::findRuntime(const juce::String& deviceId) noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(), [&](const Device& device) {
        return effectDeviceId(device.spec) == deviceId;
    });
    return found != devices.end() ? found->effect.get() : nullptr;
}

const EffectRuntime* PluginChain::findRuntime(const juce::String& deviceId) const noexcept {
    const auto found = std::find_if(devices.begin(), devices.end(), [&](const Device& device) {
        return effectDeviceId(device.spec) == deviceId;
    });
    return found != devices.end() ? found->effect.get() : nullptr;
}

LivePluginRack* PluginChain::findDevice(const juce::String& deviceId) noexcept {
    auto* runtime = findRuntime(deviceId);
    return runtime != nullptr ? runtime->vst3() : nullptr;
}

const LivePluginRack* PluginChain::findDevice(const juce::String& deviceId) const noexcept {
    const auto* runtime = findRuntime(deviceId);
    return runtime != nullptr ? runtime->vst3() : nullptr;
}

InternalEffectRuntime* PluginChain::findInternalEffect(const juce::String& deviceId) noexcept {
    return dynamic_cast<InternalEffectRuntime*>(findRuntime(deviceId));
}

std::vector<InternalEffectMeter> PluginChain::consumeInternalEffectMeters() {
    std::vector<InternalEffectMeter> meters;
    meters.reserve(devices.size());
    for (auto& device : devices) {
        if (!device.effect->reportsGainReduction()) continue;
        const auto reduction = device.effect->consumeGainReduction();
        meters.push_back({effectDeviceId(device.spec), reduction.peakDb, reduction.averageDb});
    }
    return meters;
}

}  // namespace riffra
