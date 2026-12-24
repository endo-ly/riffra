#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <limits>
#include <string>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
// A native effect must never diverge; +60 dBFS leaves ample room above unity.
constexpr double kDivergenceCeiling = 1000.0;

const std::vector<double> kSampleRates{44'100.0, 48'000.0, 88'200.0, 96'000.0, 192'000.0};

std::vector<InternalEffectTypeSpec> effectTypes() { return test::registeredEffectTypes(); }

/// Parameter whose change is audible on its own, and the value it jumps to.
struct AudibleChange final {
    std::string id;
    double value = 0.0;
};

AudibleChange audibleChange(const InternalEffectTypeSpec& type) {
    switch (type.kind) {
        case InternalEffectKindSpec::eq:
            return {"band3_gain_db", 12.0};
        case InternalEffectKindSpec::compressor:
            if (type.mode == InternalEffectModeSpec::character) return {"pressure", 80.0};
            return {"threshold_db", -36.0};
        case InternalEffectKindSpec::gate:
            return {"threshold_db", 0.0};
        case InternalEffectKindSpec::limiter:
            return {"boost_db", 12.0};
        case InternalEffectKindSpec::utility:
            return {"width", 0.0};
        case InternalEffectKindSpec::transient_shaper:
            return {"output_db", 12.0};
        case InternalEffectKindSpec::filter:
            return {"cutoff_hz", 300.0};
        case InternalEffectKindSpec::delay:
            return {"ducking", 100.0};
        case InternalEffectKindSpec::phaser:
            return {"rate_hz", 5.0};
        case InternalEffectKindSpec::flanger:
            return {"depth", 100.0};
        case InternalEffectKindSpec::tremolo:
            return {"depth", 100.0};
        case InternalEffectKindSpec::clipper:
            return {"boost_db", 12.0};
        case InternalEffectKindSpec::saturator:
            switch (type.mode) {
                case InternalEffectModeSpec::drive:
                    return {"drive", 80.0};
                default:
                    return {"drive_db", 12.0};
            }
        case InternalEffectKindSpec::bitcrusher:
            // A bit depth or rate switch only moves the quantization grid, so its
            // step never rises above the output's own quantization noise; the
            // trim is the switch that can click.
            return {"output_db", 12.0};
        case InternalEffectKindSpec::reverb:
            return type.mode == InternalEffectModeSpec::ambient ? AudibleChange{"size", 20.0}
                                                                : AudibleChange{"decay", 90.0};
        case InternalEffectKindSpec::chorus:
            return {"depth_ms", 12.0};
    }
    return {};
}

/// Input for the switching tests: anti-phase for `utility`, one tone at half
/// scale for every other effect.
StereoBuffer switchingInput(const InternalEffectTypeSpec& type, const std::size_t length) {
    if (type.kind == InternalEffectKindSpec::utility)
        return test::antiPhaseSine(length, kSampleRate, 1000.0, 0.5);
    return test::sine(length, kSampleRate, 1000.0, 0.5);
}

/// Settings away from the defaults that engage each effect's audible stage.
std::vector<double> characterValues(const InternalEffectTypeSpec& type) {
    switch (type.kind) {
        case InternalEffectKindSpec::bitcrusher:
            return test::valuesWith(type, {{"bits", 4.0}});
        default: {
            const auto change = audibleChange(type);
            return test::valuesWith(type, {{change.id.c_str(), change.value}});
        }
    }
}

/// Steady output of one catalog entry over the whole input.
StereoBuffer renderSteady(const InternalEffectTypeSpec& type, const std::vector<double>& values,
                          const StereoBuffer& input) {
    auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize, values);
    return test::render(*effect, input, 256);
}

/// Per-sample difference of two buffers.
StereoBuffer differenceOf(const StereoBuffer& left, const StereoBuffer& right) {
    StereoBuffer result(left.size());
    for (std::size_t index = 0; index < left.size(); ++index) {
        result.left[index] = left.left[index] - right.left[index];
        result.right[index] = left.right[index] - right.right[index];
    }
    return result;
}

/// Input delayed by `latency` samples, silence before it.
StereoBuffer delayedBy(const StereoBuffer& input, const std::size_t latency) {
    StereoBuffer result(input.size());
    for (std::size_t index = latency; index < input.size(); ++index) {
        result.left[index] = input.left[index - latency];
        result.right[index] = input.right[index - latency];
    }
    return result;
}

TEST(InternalEffectSmokeTest, StaysFiniteAndBoundedOnEverySignal) {
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
        const auto render = [&](const StereoBuffer& input) {
            auto output = test::render(*effect, input, 256);
            EXPECT_TRUE(output.isFinite());
            EXPECT_LT(output.peak(), kDivergenceCeiling);
            return output;
        };
        render(test::silence(4096));
        render(test::unitImpulse(4096));
        for (const auto hz : {100.0, 1000.0, 10'000.0})
            render(test::sine(4096, kSampleRate, hz, 0.999));
        render(test::whiteNoise(4096, 1.0, 12345U));
    }
}

TEST(InternalEffectSmokeTest, RecoversFromANonFiniteInput) {
    constexpr std::size_t kPoisonedSample = 10;
    constexpr std::size_t kBlock = 256;
    for (const auto& type : effectTypes()) {
        for (const auto bypassed : {false, true}) {
            SCOPED_TRACE(test::effectName(type));
            SCOPED_TRACE(bypassed);
            auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize, {}, bypassed);
            auto poisoned = test::sine(512, kSampleRate, 1000.0, 0.5);
            poisoned.left[kPoisonedSample] = std::numeric_limits<float>::quiet_NaN();
            poisoned.right[kPoisonedSample] = std::numeric_limits<float>::infinity();

            const auto broken = test::render(*effect, poisoned, kBlock);
            const auto recovered =
                test::render(*effect, test::sine(4096, kSampleRate, 1000.0, 0.5), kBlock);

            EXPECT_TRUE(recovered.isFinite());
            EXPECT_TRUE(broken.isFinite());
            // The block the poisoned sample leaves in is silenced entirely.
            const auto leaves =
                kPoisonedSample + static_cast<std::size_t>(effect->latencySamples());
            const auto silenced = leaves / kBlock * kBlock;
            for (auto index = silenced; index < silenced + kBlock; ++index) {
                EXPECT_EQ(broken.left[index], 0.0f);
                EXPECT_EQ(broken.right[index], 0.0f);
            }
            EXPECT_GT(recovered.peak(), 0.0f);
        }
    }
}

TEST(InternalEffectSmokeTest, AccumulatesNoDcOffset) {
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
        const auto quiet = test::render(*effect, test::silence(4800), 256);
        EXPECT_EQ(test::meanValue(quiet.left), 0.0);

        effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
        const auto symmetric =
            test::render(*effect, test::sine(4800, kSampleRate, 1000.0, 0.5), 256);
        // Over whole periods after the latency, the residual is the 2f ripple of
        // the gain envelope, far below -60 dBFS.
        EXPECT_LT(std::abs(test::meanValue(test::take(symmetric, 2400, 2400).left)), 1.0e-3);
    }
}

TEST(InternalEffectSmokeTest, AccumulatesNoDcOffsetAwayFromTheDefaults) {
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        auto effect =
            test::makeRuntime(type, kSampleRate, kMaximumBlockSize, characterValues(type));
        const auto symmetric =
            test::render(*effect, test::sine(48'000, kSampleRate, 1000.0, 0.5), 256);
        EXPECT_LT(std::abs(test::meanValue(symmetric.left)), 1.0e-3);
    }
}

TEST(InternalEffectSmokeTest, IsDeterministicAfterReset) {
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
        const auto input = test::sine(4096, kSampleRate, 1000.0, 0.5);
        const auto first = test::render(*effect, input, 256);
        effect->reset();
        const auto second = test::render(*effect, input, 256);
        EXPECT_EQ(test::maximumDifference(first, second), 0.0);
    }
}

TEST(InternalEffectSmokeTest, DoesNotDependOnTheBlockSize) {
    const TimelineTimebase timebase;
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        const auto input = test::sine(8192, kSampleRate, 1000.0, 0.5);
        const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
        auto small = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
        auto large = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
        const auto fine = test::render(*small, input, 64, {}, 0, &transport);
        const auto coarse = test::render(*large, input, 512, {}, 0, &transport);
        EXPECT_LT(test::maximumDifference(fine, coarse), 1.0e-5);
    }
}

TEST(InternalEffectSmokeTest, DoesNotDependOnTheBlockSizeDuringAutomation) {
    constexpr std::int64_t kAutomationEnd = 4096;
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        const auto parameterId = audibleChange(type).id;
        const auto points = std::vector<AutomationRuntime::Point>{
            {0, 0.2f}, {kAutomationEnd, 0.9f}, {2 * kAutomationEnd, 0.35f}};
        const auto input = type.kind == InternalEffectKindSpec::utility
                               ? test::antiPhaseSine(8192, kSampleRate, 1000.0, 0.5)
                               : test::sine(8192, kSampleRate, 1000.0, 0.5);
        const auto renderBlocks = [&](const int blockSize) {
            auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
            auto automation = std::vector<PluginParameterAutomation>{
                test::internalAutomation(*effect, type, parameterId, points)};
            return test::render(*effect, input, blockSize, automation);
        };
        const auto fine = renderBlocks(64);
        const auto unaligned = renderBlocks(441);
        const auto coarse = renderBlocks(512);
        EXPECT_LT(test::maximumDifference(fine, coarse), 1.0e-5);
        EXPECT_LT(test::maximumDifference(unaligned, coarse), 1.0e-5);
    }
}

TEST(InternalEffectSmokeTest, SmoothsAnAudibleParameterChange) {
    constexpr std::size_t kChangeSample = 4864;
    constexpr std::size_t kLength = 14'400;
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        const auto change = audibleChange(type);
        auto values = test::defaultValues(type);
        values[test::parameterIndex(type, change.id)] = change.value;
        const auto input = switchingInput(type, kLength);
        auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize);
        StereoBuffer output(kLength);
        constexpr std::size_t kChunk = 256;
        for (std::size_t offset = 0; offset < kLength; offset += kChunk) {
            if (offset == kChangeSample) effect->applyPreviewValues(values);
            const auto count = std::min(kChunk, kLength - offset);
            StereoBuffer slice(count);
            std::copy(input.left.begin() + static_cast<std::ptrdiff_t>(offset),
                      input.left.begin() + static_cast<std::ptrdiff_t>(offset + count),
                      slice.left.begin());
            std::copy(input.right.begin() + static_cast<std::ptrdiff_t>(offset),
                      input.right.begin() + static_cast<std::ptrdiff_t>(offset + count),
                      slice.right.begin());
            const auto rendered = test::render(*effect, slice, static_cast<int>(count), {},
                                               static_cast<std::int64_t>(offset));
            std::copy(rendered.left.begin(), rendered.left.end(),
                      output.left.begin() + static_cast<std::ptrdiff_t>(offset));
            std::copy(rendered.right.begin(), rendered.right.end(),
                      output.right.begin() + static_cast<std::ptrdiff_t>(offset));
        }

        // Judge the switch against the high-frequency content of the same
        // output around it: the steady span before the change, the transition
        // span (100 ms, twenty smoothing time constants), and the settled span
        // after it. A click is energy that only the transition adds, so the
        // transition peak may not exceed the larger of the two steady spans
        // by more than 1 dB, and never needs to stay below -40 dBFS when an
        // effect's own harmonics already exceed it.
        constexpr std::size_t kSteadySamples = 1024;
        constexpr std::size_t kTransitionSamples = 4800;
        const auto beforeDb = test::decibels(test::residualPeakAbove(
            output.left, kSampleRate, 4000.0, kChangeSample - kSteadySamples, kChangeSample));
        const auto transitionDb = test::decibels(test::residualPeakAbove(
            output.left, kSampleRate, 4000.0, kChangeSample, kChangeSample + kTransitionSamples));
        const auto afterDb = test::decibels(test::residualPeakAbove(
            output.left, kSampleRate, 4000.0, kChangeSample + kTransitionSamples,
            kChangeSample + kTransitionSamples + kSteadySamples));
        EXPECT_LE(transitionDb, std::max(-40.0, std::max(beforeDb, afterDb) + 1.0))
            << "before " << beforeDb << " dB, transition " << transitionDb << " dB, after "
            << afterDb << " dB";
    }
}

TEST(InternalEffectSmokeTest, CrossfadesBypassTogglesToDryAndBack) {
    constexpr std::size_t kBypassSample = 2560;
    constexpr std::size_t kUnbypassSample = 6400;
    constexpr std::size_t kLength = 10'240;
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        const auto change = audibleChange(type);
        auto values = test::defaultValues(type);
        values[test::parameterIndex(type, change.id)] = change.value;
        const auto input = switchingInput(type, kLength);
        auto effect = test::makeRuntime(type, kSampleRate, kMaximumBlockSize, values);
        StereoBuffer output(kLength);
        constexpr std::size_t kChunk = 256;
        for (std::size_t offset = 0; offset < kLength; offset += kChunk) {
            if (offset == kBypassSample) effect->setBypassed(true);
            if (offset == kUnbypassSample) effect->setBypassed(false);
            const auto count = std::min(kChunk, kLength - offset);
            StereoBuffer slice(count);
            std::copy_n(input.left.begin() + static_cast<std::ptrdiff_t>(offset), count,
                        slice.left.begin());
            std::copy_n(input.right.begin() + static_cast<std::ptrdiff_t>(offset), count,
                        slice.right.begin());
            const auto rendered = test::render(*effect, slice, static_cast<int>(count), {},
                                               static_cast<std::int64_t>(offset));
            std::copy(rendered.left.begin(), rendered.left.end(),
                      output.left.begin() + static_cast<std::ptrdiff_t>(offset));
            std::copy(rendered.right.begin(), rendered.right.end(),
                      output.right.begin() + static_cast<std::ptrdiff_t>(offset));
        }

        // After the 15 ms bypass crossfade settles, the output matches the dry
        // input bit-for-bit, delayed by the latency the effect reports.
        const auto latency = static_cast<std::size_t>(std::max(0, effect->latencySamples()));
        for (std::size_t index = kBypassSample + 1024; index < kUnbypassSample; ++index) {
            EXPECT_EQ(output.left[index], input.left[index - latency]);
            EXPECT_EQ(output.right[index], input.right[index - latency]);
        }
        // After unbypassing settles, the wet processing returns.
        auto wetDifference = 0.0f;
        for (std::size_t index = kUnbypassSample + 1024 + latency; index < kLength; ++index)
            wetDifference =
                std::max(wetDifference, std::abs(output.left[index] - input.left[index - latency]));
        EXPECT_GT(wetDifference, 0.05f);
        // The ideal transition blends the steady wet output and the delayed
        // dry input along the 15 ms bypass crossfade; only a click in the
        // actual output leaves a high-frequency residual against it.
        const auto wet = renderSteady(type, values, input);
        const auto dry = delayedBy(input, latency);
        StereoBuffer ideal(kLength);
        const auto fadeSamples = 0.015 * kSampleRate;
        for (std::size_t index = 0; index < kLength; ++index) {
            double progress = 0.0;
            const StereoBuffer* from = &wet;
            const StereoBuffer* to = &wet;
            if (index >= kBypassSample && index < kUnbypassSample) {
                from = &wet;
                to = &dry;
                progress = std::min(1.0, static_cast<double>(index - kBypassSample) / fadeSamples);
            } else if (index >= kUnbypassSample) {
                from = &dry;
                to = &wet;
                progress =
                    std::min(1.0, static_cast<double>(index - kUnbypassSample) / fadeSamples);
            }
            ideal.left[index] = static_cast<float>(
                static_cast<double>(from->left[index]) +
                (static_cast<double>(to->left[index]) - from->left[index]) * progress);
            ideal.right[index] = static_cast<float>(
                static_cast<double>(from->right[index]) +
                (static_cast<double>(to->right[index]) - from->right[index]) * progress);
        }
        const auto difference = differenceOf(output, ideal);
        const auto residualIn =
            test::residualPeakAbove(difference.left, kSampleRate, 4000.0, kBypassSample,
                                    std::min(kLength, kBypassSample + 4800));
        const auto residualOut =
            test::residualPeakAbove(difference.left, kSampleRate, 4000.0, kUnbypassSample,
                                    std::min(kLength, kUnbypassSample + 4800));
        EXPECT_LT(test::decibels(std::max(residualIn, residualOut)), -40.0);
    }
}

TEST(InternalEffectSmokeTest, RunsAtEverySupportedSampleRate) {
    for (const auto& type : effectTypes()) {
        SCOPED_TRACE(test::effectName(type));
        for (const auto sampleRate : kSampleRates) {
            SCOPED_TRACE(sampleRate);
            auto effect = test::makeRuntime(type, sampleRate, kMaximumBlockSize);
            const auto output =
                test::render(*effect, test::sine(4096, sampleRate, 1000.0, 0.5), 256);
            EXPECT_TRUE(output.isFinite());
            EXPECT_LT(output.peak(), kDivergenceCeiling);
            EXPECT_GT(output.peak(), 0.0f);
        }
    }
}

}  // namespace
}  // namespace riffra::effects
