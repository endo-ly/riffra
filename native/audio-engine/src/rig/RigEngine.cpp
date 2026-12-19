#include "RigEngine.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <thread>
#include <utility>
#include <vector>

#include "plugins/PluginRackHelpers.h"

namespace riffra {

RigEngine::Use::Use(const RigEngine& owner) noexcept : engine(owner) {
    // Announce the lookup before loading the pointer: replacement waits for
    // announced lookups before it can destroy the instance they may reach.
    engine.lookups.fetch_add(1, std::memory_order_acq_rel);
    current = engine.active.load(std::memory_order_acquire);
    if (current != nullptr) current->users.fetch_add(1, std::memory_order_acq_rel);
    engine.lookups.fetch_sub(1, std::memory_order_acq_rel);
}

RigEngine::Use::~Use() {
    if (current != nullptr) current->users.fetch_sub(1, std::memory_order_acq_rel);
}

bool RigEngine::projectionReusesDevice(const juce::String& deviceId,
                                       const RigProjectionSpec& projection, const double sampleRate,
                                       const int blockSize) const {
    if (owned == nullptr || owned->sampleRate != sampleRate || owned->blockSize != blockSize ||
        owned->projection.rigId != projection.rigId)
        return false;
    const auto next =
        std::find_if(projection.effects.begin(), projection.effects.end(),
                     [&](const auto& effect) { return effectDeviceId(effect) == deviceId; });
    if (next == projection.effects.end()) return false;
    const auto previous =
        std::find_if(owned->projection.effects.begin(), owned->projection.effects.end(),
                     [&](const auto& effect) { return effectDeviceId(effect) == deviceId; });
    if (previous == owned->projection.effects.end()) return false;
    if (const auto* plugin = std::get_if<Vst3EffectSpec>(&*next)) {
        const auto* existing = std::get_if<Vst3EffectSpec>(&*previous);
        if (existing == nullptr || existing->path != plugin->path ||
            existing->pluginIdentifier != plugin->pluginIdentifier)
            return false;
        const auto* rack = owned->chain->findDevice(deviceId);
        return rack != nullptr &&
               classifyPluginReuse(*rack, plugin->state) != PluginReuseBranch::rebuild;
    }
    const auto* native = std::get_if<NativeEffectSpec>(&*next);
    const auto* existing = std::get_if<NativeEffectSpec>(&*previous);
    return native != nullptr && existing != nullptr && native->effectType == existing->effectType;
}

bool RigEngine::install(const RigProjectionSpec& projection, const double sampleRate,
                        const int blockSize, juce::String& error) {
    if (projection.rigId.isEmpty()) {
        error = "A rig projection requires a rig id.";
        return false;
    }
    if (!std::isfinite(projection.gainDb)) {
        error = "A rig projection requires a finite gain.";
        return false;
    }
    if (!(sampleRate > 0.0) || blockSize <= 0) {
        error = "A rig requires an active audio device.";
        return false;
    }
    std::vector<juce::String> deviceIds;
    deviceIds.reserve(projection.effects.size());
    for (const auto& effect : projection.effects) {
        const auto& deviceId = effectDeviceId(effect);
        const auto* plugin = std::get_if<Vst3EffectSpec>(&effect);
        if (deviceId.isEmpty() || (plugin != nullptr && plugin->path.isEmpty())) {
            error = "A rig effect requires an id and path.";
            return false;
        }
        if (std::find(deviceIds.begin(), deviceIds.end(), deviceId) != deviceIds.end()) {
            error = "Rig effect ids must be unique.";
            return false;
        }
        deviceIds.push_back(deviceId);
    }

    // A projection of another rig owns its own device state, so only a
    // projection of the rig that plays may keep its prepared instances.
    const auto ownsSameRig = owned != nullptr && owned->projection.rigId == projection.rigId;
    auto chain = std::make_shared<PluginChain>();
    if (!chain->load(projection.effects, {}, sampleRate, blockSize, PluginProcessingMode::realtime,
                     error, "rig", {}, {}, nullptr, {ownsSameRig ? owned->chain.get() : nullptr}))
        return false;
    if (!chain->adopt(projection.effects)) {
        error = "The rig projection could not be applied to the prepared devices.";
        return false;
    }

    auto next = std::make_unique<Installed>();
    next->projection = projection;
    next->chain = std::move(chain);
    next->sampleRate = sampleRate;
    next->blockSize = blockSize;
    next->renderBuffer.setSize(2, blockSize, false, true, false);

    auto previous = std::exchange(owned, std::move(next));
    active.store(owned.get(), std::memory_order_release);
    if (previous != nullptr) retired.push_back(std::move(previous));
    reclaimRetired();
    return true;
}

RigEngine::~RigEngine() {
    active.store(nullptr, std::memory_order_release);
    reclaimRetired();
    // A callback still blocked inside a retired instance at teardown must not
    // make destruction hang; releasing the owning pointer leaves that object
    // alive for the blocked call rather than destroying it underneath the call.
    for (auto& previous : retired) (void)previous.release();
}

void RigEngine::reclaimRetired() noexcept {
    if (lookups.load(std::memory_order_acquire) != 0) return;
    retired.erase(std::remove_if(retired.begin(), retired.end(),
                                 [](const std::unique_ptr<Installed>& previous) {
                                     return previous == nullptr ||
                                            previous->users.load(std::memory_order_acquire) == 0;
                                 }),
                  retired.end());
}

void RigEngine::uninstall() noexcept {
    if (owned == nullptr) return;
    owned->stopping.store(true, std::memory_order_release);
    if (owned->sampleRate > 0.0 && owned->blockSize > 0) {
        // The fade takes one callback. A device that stopped, or changed its
        // format, never runs it, so the wait is bounded.
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(200);
        while (!owned->faded.load(std::memory_order_acquire) &&
               std::chrono::steady_clock::now() < deadline)
            std::this_thread::sleep_for(std::chrono::microseconds(100));
    }
    active.store(nullptr, std::memory_order_release);
    retired.push_back(std::move(owned));
    reclaimRetired();
}

juce::String RigEngine::rigId() {
    const Use use(*this);
    const auto* current = use.get();
    return current != nullptr ? current->projection.rigId : juce::String{};
}

std::shared_ptr<LivePluginRack> RigEngine::findRack(const juce::String& deviceId) {
    const Use use(*this);
    const auto* current = use.get();
    if (current == nullptr) return {};
    auto chain = current->chain;
    auto* rack = chain->findDevice(deviceId);
    if (rack == nullptr) return {};
    // The device is owned by the prepared chain, so the handle keeps the chain
    // alive for as long as its editor, or its captured state, is used.
    return std::shared_ptr<LivePluginRack>(std::move(chain), rack);
}

std::uint64_t RigEngine::revision() {
    const Use use(*this);
    const auto* current = use.get();
    return current != nullptr ? current->projection.revision : 0;
}

std::vector<InternalEffectMeter> RigEngine::consumeInternalEffectMeters() const {
    const Use use(*this);
    const auto* current = use.get();
    if (current == nullptr || current->chain == nullptr) return {};
    return current->chain->consumeInternalEffectMeters();
}

bool RigEngine::monitorsInput() noexcept {
    const Use use(*this);
    const auto* current = use.get();
    return current != nullptr && !current->faded.load(std::memory_order_acquire);
}

std::uint32_t RigEngine::inputChannel() noexcept {
    const Use use(*this);
    const auto* current = use.get();
    return current != nullptr ? current->projection.audioInputChannel : 0;
}

void RigEngine::mix(const float* const* inputChannels, const int inputChannelCount,
                    float* const* outputChannels, const int outputChannelCount,
                    const int numSamples, const double sampleRate) noexcept {
    const Use use(*this);
    auto* current = use.get();
    if (current == nullptr || current->faded.load(std::memory_order_acquire) ||
        sampleRate != current->sampleRate || numSamples <= 0)
        return;
    const auto channel = (current->projection).audioInputChannel;
    const float* source =
        inputChannels != nullptr && channel < static_cast<std::uint32_t>(inputChannelCount)
            ? inputChannels[channel]
            : nullptr;
    auto& render = current->renderBuffer;
    const auto gain =
        juce::Decibels::decibelsToGain(static_cast<float>(current->projection.gainDb), -100.0f);
    const auto stopping = current->stopping.load(std::memory_order_acquire);
    const auto chunkSize = std::max(1, current->blockSize);
    int processed = 0;
    while (processed < numSamples) {
        const auto count = std::min(chunkSize, numSamples - processed);
        const float* chainInput[1] = {source != nullptr ? source + processed : nullptr};
        std::array<float*, 2> rendered{
            render.getWritePointer(0, 0),
            render.getWritePointer(1, 0),
        };
        current->chain->process(chainInput, source != nullptr ? 1 : 0, rendered.data(), 2, count,
                                nullptr, {}, current->sampleCounter);
        current->sampleCounter += count;
        for (int outputChannel = 0; outputChannel < outputChannelCount; ++outputChannel) {
            auto* output = outputChannels[outputChannel];
            if (output == nullptr) continue;
            const auto* renderedChannel = render.getReadPointer(juce::jmin(outputChannel, 1));
            for (int sample = 0; sample < count; ++sample) {
                const auto position = processed + sample;
                const auto fade =
                    stopping ? 1.0f - static_cast<float>(position + 1) / numSamples : 1.0f;
                output[position] += renderedChannel[sample] * gain * fade;
            }
        }
        processed += count;
    }
    if (stopping) current->faded.store(true, std::memory_order_release);
}

}  // namespace riffra
