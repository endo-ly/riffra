#include "AudioRenderPipeline.h"

#include <algorithm>
#include <cmath>
#include <utility>

#include "preview/InstrumentPreviewSession.h"
#include "preview/PreviewEngine.h"
#include "timeline/TimelineEngine.h"

namespace riffra {

AudioRenderPipeline::AudioRenderPipeline(TimelineEngine& timelineIn)
    : timelineEngine(timelineIn), recordingController(timelineIn) {
    timelineEngine.setProjectBoundaryCallback([this](const std::uint64_t projectEpoch) {
        audioMetrics.requestProjectEpoch(projectEpoch);
    });
    audioMetrics.requestProjectEpoch(timelineEngine.activeProjectMeterIdentity().meterEpoch);
}

AudioRenderPipeline::~AudioRenderPipeline() { timelineEngine.setProjectBoundaryCallback({}); }

void AudioRenderPipeline::setMuteReason(const MuteReason reason, const bool active) noexcept {
    const auto bit = muteReasonBit(reason);
    if (active) {
        muteReasons.fetch_or(bit, std::memory_order_acq_rel);
        resetGainOnNextCallback.store(true, std::memory_order_release);
        previewEngine.requestPanic();
        pluginAudition.panic();
    } else {
        muteReasons.fetch_and(~bit, std::memory_order_acq_rel);
        resetGainOnNextCallback.store(true, std::memory_order_release);
    }
}

std::uint32_t AudioRenderPipeline::muteReasonBit(const MuteReason reason) noexcept {
    return static_cast<std::uint32_t>(reason);
}

void AudioRenderPipeline::setUserEmergencyMute(const bool shouldMute) noexcept {
    setMuteReason(MuteReason::UserEmergency, shouldMute);
}

void AudioRenderPipeline::setEngineTransitionMute(const bool active) noexcept {
    setMuteReason(MuteReason::EngineTransition, active);
}

void AudioRenderPipeline::setFeedbackProtection(const bool active) noexcept {
    setMuteReason(MuteReason::FeedbackProtection, active);
    feedbackSuspected.store(active, std::memory_order_release);
    if (!active) feedbackDetector.reset();
}

std::uint32_t AudioRenderPipeline::getMuteReasons() const noexcept {
    return muteReasons.load(std::memory_order_acquire);
}

bool AudioRenderPipeline::isMuted() const noexcept { return getMuteReasons() != 0; }

bool AudioRenderPipeline::hasMuteReason(const MuteReason reason) const noexcept {
    return (getMuteReasons() & muteReasonBit(reason)) != 0;
}

void AudioRenderPipeline::setDeviceFaulted(const bool faulted) noexcept {
    setMuteReason(MuteReason::DeviceFault, faulted);
}

bool AudioRenderPipeline::isDeviceFaulted() const noexcept {
    return hasMuteReason(MuteReason::DeviceFault);
}

bool AudioRenderPipeline::isPreviewing() const noexcept { return previewEngine.isPreviewing(); }

void AudioRenderPipeline::setMasterGainDb(const float gainDb) noexcept {
    const auto safeGain = juce::jlimit(kMinimumGainDb, kMaximumGainDb, gainDb);
    masterGainDb.store(safeGain, std::memory_order_release);
}

float AudioRenderPipeline::getMasterGainDb() const noexcept {
    return masterGainDb.load(std::memory_order_acquire);
}

void AudioRenderPipeline::setInputChannel(const int channel) noexcept {
    inputChannel.store(juce::jmax(0, channel), std::memory_order_release);
}

int AudioRenderPipeline::getInputChannel() const noexcept {
    return inputChannel.load(std::memory_order_acquire);
}

double AudioRenderPipeline::getSampleRate() const noexcept {
    return activeSampleRate.load(std::memory_order_acquire);
}

int AudioRenderPipeline::getBlockSize() const noexcept {
    return activeBlockSize.load(std::memory_order_acquire);
}

bool AudioRenderPipeline::startInstrumentPreview(const juce::String& definitionJson,
                                                 const juce::String& definitionBaseDir,
                                                 InstrumentPreviewSpec spec, juce::String& error) {
    return previewEngine.startInstrumentPreview(definitionJson, definitionBaseDir, std::move(spec),
                                                getSampleRate(), getBlockSize(), error);
}

void AudioRenderPipeline::silenceAndCommit(float* const* outputChannelData,
                                           const int numOutputChannels, const int numSamples,
                                           const float rawInputPeak,
                                           const std::uint64_t projectEpoch) noexcept {
    for (int channel = 0; channel < numOutputChannels; ++channel)
        if (outputChannelData[channel] != nullptr)
            juce::FloatVectorOperations::clear(outputChannelData[channel], numSamples);
    audioMetrics.recordSilencedBlock(projectEpoch, rawInputPeak);
}

void AudioRenderPipeline::processBlock(const float* const* inputChannelData,
                                       const int numInputChannels, float* const* outputChannelData,
                                       const int numOutputChannels, const int numSamples,
                                       const juce::AudioIODeviceCallbackContext&) noexcept {
    juce::ScopedNoDenormals noDenormals;
    if (audioMetrics.beginCallback(numSamples, activeSampleRate.load(std::memory_order_acquire)))
        timelineEngine.closeTrackLoadWindow();
    if (const auto published = timelineEngine.beginBlock(numSamples).publishedMasterGainDb)
        setMasterGainDb(*published);
    const auto projectEpoch = timelineEngine.activeMeterEpoch();
    audioMetrics.beginProjectBlock(projectEpoch);
    const auto callbackStarted = std::chrono::steady_clock::now();
    const auto recordDuration = [this, callbackStarted, numSamples] {
        if (audioMetrics.recordCallbackDuration(callbackStarted, numSamples,
                                                activeSampleRate.load(std::memory_order_relaxed)))
            timelineEngine.closeTrackLoadWindow();
    };
    const auto selectedChannel = inputChannel.load(std::memory_order_acquire);
    const auto* selectedInput = inputChannelData != nullptr && selectedChannel < numInputChannels
                                    ? inputChannelData[selectedChannel]
                                    : nullptr;
    const auto monitoringRoutesActive = timelineEngine.monitoringEnabled();
    std::uint64_t invalidInputSamples = 0;
    const auto peakForInput = [numSamples, &invalidInputSamples](const float* const input,
                                                                 const bool countInvalid) noexcept {
        if (input == nullptr || numSamples <= 0) return 0.0f;
        float peak = 0.0f;
        for (int sample = 0; sample < numSamples; ++sample) {
            const auto value = input[sample];
            if (!std::isfinite(value)) {
                if (countInvalid) ++invalidInputSamples;
                continue;
            }
            peak = std::max(peak, std::abs(value));
        }
        return peak;
    };
    const auto rawInputPeak = peakForInput(selectedInput, true);
    float monitoredInputPeak = 0.0f;
    bool monitoringActive = false;
    if (monitoringRoutesActive && inputChannelData != nullptr) {
        for (int channel = 0; channel < numInputChannels; ++channel) {
            if (!timelineEngine.monitoringInputChannel(channel)) continue;
            monitoringActive = true;
            if (inputChannelData[channel] == selectedInput) {
                monitoredInputPeak = std::max(monitoredInputPeak, rawInputPeak);
                continue;
            }
            monitoredInputPeak =
                std::max(monitoredInputPeak, peakForInput(inputChannelData[channel], true));
        }
    }
    // An auditioned effect plays the selected input, so it is monitored like a Track route.
    if (selectedInput != nullptr && pluginAudition.monitorsInput()) {
        monitoringActive = true;
        monitoredInputPeak = std::max(monitoredInputPeak, rawInputPeak);
    }
    // A rig monitors its own physical input, which may differ from the selected one.
    if (rigEngine.monitorsInput()) {
        const auto rigChannel = rigEngine.inputChannel();
        if (inputChannelData != nullptr && rigChannel < numInputChannels) {
            monitoringActive = true;
            monitoredInputPeak = std::max(
                monitoredInputPeak, peakForInput(inputChannelData[rigChannel],
                                                 inputChannelData[rigChannel] != selectedInput));
        }
    }
    if (invalidInputSamples > 0)
        audioMetrics.recordBlock(projectEpoch, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0.0f, 0,
                                 invalidInputSamples);

    const auto activeMuteReasons = getMuteReasons();
    if (activeMuteReasons != 0u) {
        previewEngine.applyPendingCommands(activeSampleRate.load(std::memory_order_acquire), true);
        const auto graphMayRunWhileMuted =
            (activeMuteReasons & ~muteReasonBit(MuteReason::UserEmergency)) == 0u;
        if (graphMayRunWhileMuted)
            timelineEngine.mix(inputChannelData, numInputChannels, outputChannelData,
                               numOutputChannels, numSamples);
        silenceAndCommit(outputChannelData, numOutputChannels, numSamples, rawInputPeak,
                         projectEpoch);
        recordDuration();
        return;
    }

    feedbackDetector.observe(monitoredInputPeak, numSamples, monitoringActive);
    if (feedbackDetector.consumeSuspected()) {
        muteReasons.fetch_or(muteReasonBit(MuteReason::FeedbackProtection),
                             std::memory_order_acq_rel);
        resetGainOnNextCallback.store(true, std::memory_order_release);
        feedbackSuspected.store(true, std::memory_order_release);
        previewEngine.applyPendingCommands(activeSampleRate.load(std::memory_order_acquire));
        PreviewEngine::PreviewCommand panic;
        panic.kind = PreviewEngine::PreviewCommand::Kind::panic;
        previewEngine.applyCommand(panic, activeSampleRate.load(std::memory_order_acquire));
        previewEngine.applyPendingCommands(activeSampleRate.load(std::memory_order_acquire), true);
        timelineEngine.panicActiveGraph();
        silenceAndCommit(outputChannelData, numOutputChannels, numSamples, rawInputPeak,
                         projectEpoch);
        recordDuration();
        return;
    }

    constexpr auto target = 1.0f;
    if (resetGainOnNextCallback.exchange(false, std::memory_order_acq_rel))
        currentGainLinear = 0.0f;
    float blockPreLimiterPeak = 0.0f;
    float blockOutputPeak = 0.0f;
    float blockOutputPeakLeft = 0.0f;
    float blockOutputPeakRight = 0.0f;
    std::uint64_t blockInvalidSamples = 0;

    for (int channel = 0; channel < numOutputChannels; ++channel)
        if (outputChannelData[channel] != nullptr)
            juce::FloatVectorOperations::clear(outputChannelData[channel], numSamples);

    timelineEngine.mix(inputChannelData, numInputChannels, outputChannelData, numOutputChannels,
                       numSamples);
    timelineEngine.mixMetronome(outputChannelData, numOutputChannels, numSamples);
    (void)previewEngine.tryMix(outputChannelData, numOutputChannels, numSamples,
                               activeSampleRate.load(std::memory_order_acquire));
    pluginAudition.mix(selectedInput, outputChannelData, numOutputChannels, numSamples,
                       activeSampleRate.load(std::memory_order_acquire));
    dcBlocker.processBlock(outputChannelData, numOutputChannels, numSamples);
    timelineEngine.applyMasterGain(outputChannelData, numOutputChannels, numSamples,
                                   getMasterGainDb());
    rigEngine.mix(inputChannelData, numInputChannels, outputChannelData, numOutputChannels,
                  numSamples, activeSampleRate.load(std::memory_order_acquire));

    if (currentGainLinear == target) {
        for (int channel = 0; channel < numOutputChannels; ++channel) {
            auto* const samples = outputChannelData[channel];
            if (samples == nullptr) continue;
            std::uint64_t invalid = 0;
            float peak = 0.0f;
            for (int sample = 0; sample < numSamples; ++sample) {
                const auto value = samples[sample];
                if (!std::isfinite(value)) {
                    ++invalid;
                    continue;
                }
                peak = std::max(peak, std::abs(value));
            }
            blockPreLimiterPeak = std::max(blockPreLimiterPeak, peak);
            if (invalid == 0) continue;
            for (int sample = 0; sample < numSamples; ++sample) {
                if (std::isfinite(samples[sample])) continue;
                samples[sample] = 0.0f;
                ++blockInvalidSamples;
            }
        }
    } else {
        const auto startGain = currentGainLinear;
        auto nextGain = startGain;
        for (int sample = 0; sample < numSamples; ++sample)
            nextGain = nextGain < target ? std::min(target, nextGain + fadeStep) : target;
        for (int channel = 0; channel < numOutputChannels; ++channel) {
            auto* const samples = outputChannelData[channel];
            if (samples == nullptr) continue;
            auto gain = startGain;
            for (int sample = 0; sample < numSamples; ++sample) {
                gain = gain < target ? std::min(target, gain + fadeStep) : target;
                auto value = samples[sample];
                if (!std::isfinite(value)) {
                    value = 0.0f;
                    ++blockInvalidSamples;
                }
                value *= gain;
                blockPreLimiterPeak = std::max(blockPreLimiterPeak, std::abs(value));
                samples[sample] = value;
            }
        }
        currentGainLinear = nextGain;
    }

    bool limiterReady = limiterPrepared && numOutputChannels > 0 &&
                        numOutputChannels <= static_cast<int>(limiterChannels.size());
    if (limiterReady) {
        for (int channel = 0; channel < numOutputChannels; ++channel) {
            limiterChannels[static_cast<std::size_t>(channel)] = outputChannelData[channel];
            if (limiterChannels[static_cast<std::size_t>(channel)] == nullptr) {
                limiterReady = false;
                break;
            }
        }
    }
    if (limiterReady) {
        juce::dsp::AudioBlock<float> block(limiterChannels.data(),
                                           static_cast<std::size_t>(numOutputChannels),
                                           static_cast<std::size_t>(numSamples));
        limiter.process(juce::dsp::ProcessContextReplacing<float>(block));
    }

    std::uint64_t blockHardClipSamples = 0;
    for (int channel = 0; channel < numOutputChannels; ++channel) {
        auto* const samples = outputChannelData[channel];
        if (samples == nullptr) continue;
        float peak = 0.0f;
        for (int sample = 0; sample < numSamples; ++sample) {
            auto value = samples[sample];
            if (!std::isfinite(value)) {
                value = 0.0f;
                ++blockInvalidSamples;
            }
            if (std::abs(value) > kLimiterCeiling) ++blockHardClipSamples;
            value = juce::jlimit(-kLimiterCeiling, kLimiterCeiling, value);
            samples[sample] = value;
            peak = std::max(peak, std::abs(value));
        }
        blockOutputPeak = std::max(blockOutputPeak, peak);
        if (channel == 0)
            blockOutputPeakLeft = peak;
        else if (channel == 1)
            blockOutputPeakRight = peak;
    }

    float reductionDb = 0.0f;
    if (blockPreLimiterPeak > 0.0f && blockOutputPeak > 0.0f) {
        reductionDb = juce::jmax(0.0f, juce::Decibels::gainToDecibels(juce::jmax(
                                           0.000001f, blockPreLimiterPeak / blockOutputPeak)));
    }
    audioMetrics.recordBlock(projectEpoch, rawInputPeak, blockPreLimiterPeak, blockOutputPeak,
                             blockOutputPeakLeft, blockOutputPeakRight, reductionDb,
                             blockHardClipSamples, blockInvalidSamples);
    recordDuration();
}

void AudioRenderPipeline::prepare(juce::AudioIODevice* const device) {
    // Touch the sine LUT on the message thread so lazy initialization cannot
    // land inside the realtime audio callback.
    previewEngine.prepare();
    const auto sampleRate = device != nullptr ? device->getCurrentSampleRate() : 0.0;
    activeSampleRate.store(sampleRate, std::memory_order_release);
    currentGainLinear = 0.0f;
    resetGainOnNextCallback.store(true, std::memory_order_release);
    fadeStep = sampleRate > 0.0 ? static_cast<float>(1.0 / (sampleRate * kFadeInSeconds)) : 0.0f;
    audioMetrics.resetForDevice();
    dcBlocker.prepare(
        device != nullptr
            ? static_cast<int>(device->getActiveOutputChannels().countNumberOfSetBits())
            : 0);
    feedbackDetector.prepare(sampleRate);
    const auto outputChannels =
        device != nullptr ? device->getActiveOutputChannels().countNumberOfSetBits() : 0;
    const auto blockSize = device != nullptr ? device->getCurrentBufferSizeSamples() : 0;
    activeBlockSize.store(blockSize, std::memory_order_release);
    limiterPrepared = sampleRate > 0.0 && outputChannels > 0 && blockSize > 0;
    if (limiterPrepared) {
        limiter.prepare({sampleRate, static_cast<juce::uint32>(blockSize),
                         static_cast<juce::uint32>(outputChannels)});
        limiter.setThreshold(juce::Decibels::gainToDecibels(kLimiterCeiling));
        limiter.setRelease(50.0f);
        limiter.reset();
    }
    feedbackSuspected.store(false, std::memory_order_release);
    timelineEngine.audioDeviceStarted();
}

void AudioRenderPipeline::deviceStopped() {
    timelineEngine.setRealtimeOwner(RealtimeOwner::control);
    const auto stoppedSampleRate = activeSampleRate.exchange(0.0, std::memory_order_acq_rel);
    activeBlockSize.store(0, std::memory_order_release);
    limiterPrepared = false;
    currentGainLinear = 0.0f;
    audioMetrics.resetForDevice();
    dcBlocker.reset();
    feedbackDetector.reset();
    // The callback has stopped; the control side applies the same commands.
    previewEngine.applyPendingCommands(stoppedSampleRate, true);
    previewEngine.stopPreview();
    previewEngine.applyPendingCommands(stoppedSampleRate, true);
}

}  // namespace riffra
