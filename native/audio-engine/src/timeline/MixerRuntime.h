#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <memory>
#include <vector>

#include "IdleSuspension.h"
#include "MixRouteDelay.h"
#include "TrackRuntime.h"
#include "automation/MixAutomation.h"
#include "contract/ExecutionGraph.h"
#include "plugins/PluginChain.h"

namespace riffra {

/// Prepared effect processing and mix controls shared by Groups and Returns.
struct MixerChannel final {
    juce::String id;
    std::vector<EffectDeviceSpec> effectSpecs;
    std::vector<PluginParameterAutomation> deviceAutomation;
    DeviceAutomationPreviewTracker deviceAutomationPreviews;
    std::shared_ptr<PluginChain> effects = std::make_shared<PluginChain>();
    PluginChainAlignment effectAlignment;
    juce::AudioBuffer<float> input;
    juce::AudioBuffer<float> output;
    std::atomic<float> gainDb{0.0f};
    std::atomic<float> pan{0.0f};
    AutomationPreviewValue gainPreview;
    AutomationPreviewValue panPreview;
    AutomationRuntime gainAutomation;
    AutomationRuntime panAutomation;
    bool unityCenterStereo = true;
    bool linearBalance = false;
    bool audible = true;
    bool hasInput = false;
    bool hasAudibleInput = false;
    bool hasNonLowLatencyInput = false;
    std::vector<TrackRuntime*> lowLatencySources;
    std::int64_t inputLatency = 0;
    std::int64_t outputLatency = 0;
    IdleSuspension idleSuspension;
    TrackMeterAccumulator meter;
    [[nodiscard]] bool lowLatency() const noexcept {
        return hasInput && !hasNonLowLatencyInput && !lowLatencySources.empty() &&
               std::all_of(lowLatencySources.begin(), lowLatencySources.end(),
                           [](const auto* source) { return source->lowLatencyMonitoring(); });
    }

    void prepareIdleSuspension(const bool enabled, const double sampleRate) noexcept {
        idleSuspension.prepare(enabled, sampleRate, effects->tailSamples());
    }

    [[nodiscard]] bool hasPendingActivity(const int sampleCount, const std::int64_t rangeStart,
                                          const bool playing) const noexcept {
        return effects->hasPendingActivity() ||
               effects->hasActiveSidechainInput(sampleCount, IdleSuspension::silencePeak) ||
               deviceAutomationPreviews.hasPendingActivity() ||
               (playing &&
                automationChangesInRange(deviceAutomation, rangeStart - inputLatency, sampleCount));
    }

    [[nodiscard]] bool requiresProcessing(const int sampleCount, const std::int64_t rangeStart,
                                          const bool playing) const noexcept {
        return idleSuspension.requiresProcessing(
            hasPendingActivity(sampleCount, rangeStart, playing), input, sampleCount);
    }

    void process(const int sampleCount, const std::int64_t rangeStart, const bool playing,
                 const PluginTransportPosition* transport = nullptr) noexcept {
        const auto pending = hasPendingActivity(sampleCount, rangeStart, playing);
        if (!idleSuspension.requiresProcessing(pending, input, sampleCount)) {
            // A suspended graph still advances the native effects it owns, so
            // resuming it matches an offline render of the same audio.
            effects->advanceSilence(sampleCount);
            output.clear(0, sampleCount);
            return;
        }
        const auto previewRevision = deviceAutomationPreviews.currentRevision();
        effects->process(input.getArrayOfReadPointers(), 2, output.getArrayOfWritePointers(), 2,
                         sampleCount, nullptr, deviceAutomation, rangeStart - inputLatency, playing,
                         &effectAlignment, transport);
        deviceAutomationPreviews.markProcessed(previewRevision);
        idleSuspension.observe(sampleCount, pending, output);
        MixAutomationCursor cursor(gainAutomation, panAutomation, rangeStart - outputLatency,
                                   sampleCount, gainDb.load(std::memory_order_acquire),
                                   pan.load(std::memory_order_acquire), unityCenterStereo, playing,
                                   gainPreview.current(), panPreview.current(), linearBalance);
        if (gainAutomation.empty() && panAutomation.empty()) {
            const auto gains = cursor.next();
            if (!audible) {
                output.clear(0, sampleCount);
            } else {
                juce::FloatVectorOperations::multiply(output.getWritePointer(0), gains.left,
                                                      sampleCount);
                juce::FloatVectorOperations::multiply(output.getWritePointer(1), gains.right,
                                                      sampleCount);
            }
        } else {
            for (int sample = 0; sample < sampleCount; ++sample) {
                const auto gains = cursor.next();
                output.setSample(0, sample,
                                 audible ? output.getSample(0, sample) * gains.left : 0.0f);
                output.setSample(1, sample,
                                 audible ? output.getSample(1, sample) * gains.right : 0.0f);
            }
        }
        const auto left = measureChannelLevels(output.getReadPointer(0), sampleCount);
        const auto right = measureChannelLevels(output.getReadPointer(1), sampleCount);
        meter.recordBlock(left.peak, right.peak, left.rms, right.rms);
    }
};

/// One Track or Bus output entering a Group, Return, or Master.
struct MixerRoute final {
    juce::String sendId;
    TrackRuntime* track = nullptr;
    MixerChannel* destinationBus = nullptr;
    MixerChannel* sourceBus = nullptr;
    juce::AudioBuffer<float>* source = nullptr;
    juce::AudioBuffer<float>* destination = nullptr;
    std::atomic<float> gain{1.0f};
    bool audible = true;
    bool allowLowLatencyBypass = false;
    AutomationRuntime levelAutomation;
    AutomationPreviewValue levelPreview;
    MixRouteDelay delay;

    void mix(const int sampleCount, const std::int64_t rangeStart, const bool playing) noexcept {
        const auto lowLatency = sourceBus != nullptr ? sourceBus->lowLatency()
                                                     : allowLowLatencyBypass && track != nullptr &&
                                                           track->lowLatencyPdcBypassActive();
        const auto latency = sourceBus != nullptr ? sourceBus->outputLatency
                             : track != nullptr   ? track->routeLatencySamples
                                                  : 0;
        const auto preview = levelPreview.current();
        const auto routeGain = preview ? juce::Decibels::decibelsToGain(*preview)
                                       : gain.load(std::memory_order_acquire);
        const auto automated = playing && !preview && !levelAutomation.empty();
        delay.add(*source, *destination, sampleCount, routeGain, audible, lowLatency,
                  automated ? &levelAutomation : nullptr, rangeStart - latency);
    }
};

/// Immutable routing with prepared buffers and reusable plugin instances.
struct MixerRuntime final {
    std::vector<std::unique_ptr<MixerChannel>> buses;
    std::vector<MixerChannel*> parallelChannels;
    std::vector<std::unique_ptr<MixerRoute>> trackRoutes;
    std::vector<std::unique_ptr<MixerRoute>> busRoutes;
    std::vector<std::unique_ptr<MixerRoute>> sidechainRoutes;
    /// Sidechain routes targeting Bus or Master effects, in deterministic graph order.
    std::vector<MixerRoute*> busAndMasterSidechainRoutes;
    std::vector<EffectDeviceSpec> masterEffectSpecs;
    std::vector<PluginParameterAutomation> masterDeviceAutomation;
    DeviceAutomationPreviewTracker masterDeviceAutomationPreviews;
    std::shared_ptr<PluginChain> masterEffects = std::make_shared<PluginChain>();
    PluginChainAlignment masterEffectAlignment;
    juce::AudioBuffer<float> masterInput;
    juce::AudioBuffer<float> masterOutput;
    std::int64_t masterInputLatency = 0;
    IdleSuspension masterIdleSuspension;
    AutomationRuntime masterGainAutomation;
    AutomationPreviewValue masterGainPreview;

    [[nodiscard]] MixerChannel* findBus(const juce::String& id) const noexcept {
        for (const auto& bus : buses)
            if (bus->id == id) return bus.get();
        return nullptr;
    }

    void reset() noexcept {
        masterInput.clear();
        masterOutput.clear();
        masterIdleSuspension.reset();
        masterEffects->allNotesOff();
        masterEffects->resetSidechainState();
        masterEffectAlignment.reset();
        for (auto& bus : buses) {
            bus->input.clear();
            bus->output.clear();
            bus->idleSuspension.reset();
            bus->effects->allNotesOff();
            bus->effects->resetSidechainState();
            bus->effectAlignment.reset();
        }
        for (auto& route : trackRoutes) route->delay.reset();
        for (auto& route : busRoutes) route->delay.reset();
        for (auto& route : sidechainRoutes) route->delay.reset();
    }
};

}  // namespace riffra
