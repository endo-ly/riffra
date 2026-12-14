/* ========================================
 *  PurestDrive - PurestDrive.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "DriveSaturatorProcessor.h"

#include <algorithm>
#include <array>
#include <cmath>

namespace riffra::effects {
namespace {

inline constexpr std::size_t kDrive = catalogIndex(saturatorDriveParameters, "drive");
inline constexpr std::size_t kMix = catalogIndex(saturatorDriveParameters, "mix");
inline constexpr std::size_t kOutputDb = catalogIndex(saturatorDriveParameters, "output_db");

/// Input gain one percent of drive applies before the sine stage, in dB.
constexpr double kDrivePreGainDbPerPercent = 0.18;

[[nodiscard]] double preGainFor(const double drivePercent) noexcept {
    return decibelsToGain(drivePercent * kDrivePreGainDbPerPercent);
}

}  // namespace

void DriveSaturatorProcessor::prepare(const double value, const int) {
    drive.prepare(std::max(1.0, value), ParameterSmoother::Domain::linear);
    mix.prepare(std::max(1.0, value), ParameterSmoother::Domain::linear);
    output.prepare(std::max(1.0, value));
    setCatalogDefaults(*this, saturatorDriveParameters);
    reset();
}

void DriveSaturatorProcessor::setParameterValues(const std::span<const double> values,
                                                 const std::uint32_t immediateMask) noexcept {
    if (values.size() < saturatorDriveParameters.size()) return;
    applyParameter(drive, values, kDrive, immediateMask);
    applyParameter(mix, values, kMix, immediateMask);
    output.setTarget(values[kOutputDb], isImmediate(immediateMask, kOutputDb));
}

void DriveSaturatorProcessor::beginSegment(const int samples) noexcept {
    drive.advance(samples);
    mix.advance(samples);
    output.beginSegment(samples);
    driveAmount.moveTo(drive.value() * 0.01, samples);
    preGain.moveTo(preGainFor(drive.value()), samples);
    mixAmount.moveTo(std::clamp(mix.value() * 0.01, 0.0, 1.0), samples);
}

void DriveSaturatorProcessor::process(const InternalEffectBlock& block) noexcept {
    if (block.numSamples <= 0 || block.output == nullptr) return;
    const auto channelCount = std::min(2, block.outputChannelCount);
    if (channelCount <= 0) return;
    auto offset = 0;
    auto phase = block.controlPhase;
    while (offset < block.numSamples) {
        const auto segment = std::min(block.numSamples - offset, kControlGridSamples - phase);
        if (phase == 0) beginSegment(kControlGridSamples);
        for (auto sample = 0; sample < segment; ++sample) {
            const auto index = offset + sample;
            const auto intensity = driveAmount.next();
            const auto push = preGain.next();
            const auto wetAmount = mixAmount.next();
            const auto trim = output.next();
            std::array<double, 2> wet{};
            for (auto channel = 0; channel < 2; ++channel) {
                const auto position = static_cast<std::size_t>(channel);
                const auto driven = block.inputSample(channel, index) * push;
                const auto saturated = std::sin(driven);
                const auto apply = std::abs(previousSample[position] + saturated) * 0.5 * intensity;
                wet[position] = (driven * (1.0 - apply) + saturated * apply) / push;
                previousSample[position] = saturated;
            }
            for (auto channel = 0; channel < channelCount; ++channel) {
                auto* const destination = block.output[channel];
                if (destination == nullptr) continue;
                const auto dry = block.drySample(channel, index);
                const auto blended =
                    dry + (wet[static_cast<std::size_t>(channel)] - dry) * wetAmount;
                destination[index] = static_cast<float>(blended * trim);
            }
        }
        offset += segment;
        phase = (phase + segment) % kControlGridSamples;
    }
}

void DriveSaturatorProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    drive.advance(numSamples);
    mix.advance(numSamples);
    output.advanceSilence(numSamples);
    driveAmount.snapTo(drive.value() * 0.01);
    preGain.snapTo(preGainFor(drive.value()));
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    previousSample = {};
}

void DriveSaturatorProcessor::reset() noexcept {
    drive.snapToTarget();
    mix.snapToTarget();
    output.snapToTarget();
    driveAmount.snapTo(drive.value() * 0.01);
    preGain.snapTo(preGainFor(drive.value()));
    mixAmount.snapTo(std::clamp(mix.value() * 0.01, 0.0, 1.0));
    previousSample = {};
}

}  // namespace riffra::effects
