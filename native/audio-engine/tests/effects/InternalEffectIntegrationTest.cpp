#include <gtest/gtest.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <fstream>
#include <numbers>
#include <string>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"
#include "support/TimelineTestSupport.h"

namespace riffra {
namespace {

using effects::test::effectSpec;
using effects::test::nativeEffect;
using effects::test::projectedType;

constexpr std::uint32_t kSampleRate = 48'000;
constexpr int kMaximumBlockSize = 512;
constexpr std::uint64_t kEndTick = 960;

InternalEffectTypeSpec eqType() {
    return projectedType({effects::InternalEffectKind::eq, effects::CompressorMode::clean});
}

InternalEffectTypeSpec compressorType() {
    return projectedType({effects::InternalEffectKind::compressor, effects::CompressorMode::clean});
}

InternalEffectTypeSpec utilityType() {
    return projectedType({effects::InternalEffectKind::utility, effects::CompressorMode::clean});
}

/// Writes a stereo sine wave into `file`.
bool writeSineWave(const juce::File& file, const double sampleRate, const int frames,
                   const double hz, const double amplitude) {
    std::ofstream stream(file.getFullPathName().toStdString(), std::ios::binary | std::ios::trunc);
    if (!stream) return false;
    constexpr std::uint16_t kChannels = 2;
    const auto dataBytes = static_cast<std::uint32_t>(frames) * kChannels * sizeof(std::int16_t);
    const auto byteRate = static_cast<std::uint32_t>(sampleRate) * kChannels *
                          static_cast<std::uint32_t>(sizeof(std::int16_t));
    const auto writeU16 = [&stream](const std::uint16_t value) {
        stream.write(reinterpret_cast<const char*>(&value), sizeof(value));
    };
    const auto writeU32 = [&stream](const std::uint32_t value) {
        stream.write(reinterpret_cast<const char*>(&value), sizeof(value));
    };
    stream.write("RIFF", 4);
    writeU32(36 + dataBytes);
    stream.write("WAVEfmt ", 8);
    writeU32(16);
    writeU16(1);
    writeU16(kChannels);
    writeU32(static_cast<std::uint32_t>(sampleRate));
    writeU32(byteRate);
    writeU16(static_cast<std::uint16_t>(kChannels * sizeof(std::int16_t)));
    writeU16(16);
    stream.write("data", 4);
    writeU32(dataBytes);
    for (int index = 0; index < frames; ++index) {
        const auto value = static_cast<std::int16_t>(std::lround(
            amplitude * 32767.0 * std::sin(2.0 * std::numbers::pi * hz * index / sampleRate)));
        stream.write(reinterpret_cast<const char*>(&value), sizeof(value));
        stream.write(reinterpret_cast<const char*>(&value), sizeof(value));
    }
    return stream.good();
}

/// The three foundation effects in one chain, each with a non-default setting.
std::vector<EffectDeviceSpec> foundationChain() {
    auto eq = effects::test::defaultValues(eqType());
    eq[effects::test::parameterIndex(eqType(), "band3_gain_db")] = 6.0;
    eq[effects::test::parameterIndex(eqType(), "hpf_enabled")] = 1.0;
    eq[effects::test::parameterIndex(eqType(), "hpf_hz")] = 90.0;
    auto compressor = effects::test::defaultValues(compressorType());
    compressor[effects::test::parameterIndex(compressorType(), "threshold_db")] = -30.0;
    compressor[effects::test::parameterIndex(compressorType(), "ratio")] = 4.0;
    auto utility = effects::test::defaultValues(utilityType());
    utility[effects::test::parameterIndex(utilityType(), "width")] = 140.0;
    return {nativeEffect("fx:eq", eqType(), std::move(eq)),
            nativeEffect("fx:compressor", compressorType(), std::move(compressor)),
            nativeEffect("fx:utility", utilityType(), std::move(utility))};
}

TimelineSnapshotSpec clipSnapshot(const juce::File& clip) {
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:audio");
    track.panLaw = "unityCenterStereo";
    track.effects = foundationChain();
    AudioClipSpec spec;
    spec.id = "clip:source";
    spec.path = clip.getFullPathName();
    spec.sourceSampleRate = kSampleRate;
    spec.sourceStartFrame = 0;
    spec.sourceEndFrame = 12'000;
    spec.durationFrames = 12'000;
    spec.durationSampleRate = kSampleRate;
    spec.fadeShape = FadeShapeSpec::linear;
    track.audioClips.push_back(std::move(spec));
    snapshot.graph.tracks.push_back(std::move(track));
    return snapshot;
}

std::vector<float> readWaveform(const juce::File& file, juce::AudioFormatManager& formats,
                                const int frames) {
    auto reader = std::unique_ptr<juce::AudioFormatReader>(formats.createReaderFor(file));
    juce::AudioBuffer<float> samples(2, frames);
    samples.clear();
    if (reader != nullptr) reader->read(&samples, 0, frames, 0, true, true);
    std::vector<float> result(static_cast<std::size_t>(frames) * 2, 0.0f);
    for (int channel = 0; channel < 2; ++channel)
        std::copy_n(samples.getReadPointer(channel), frames,
                    result.begin() + static_cast<std::ptrdiff_t>(channel * frames));
    return result;
}

TEST(InternalEffectIntegrationTest, KeepsTheOutputIndependentOfTheBlockSize) {
    // Arrange
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("source.wav");
    ASSERT_TRUE(writeSineWave(clip, kSampleRate, 12'000, 1000.0, 0.5));
    // Start the clip after the 5 ms realtime transport fade-in (400 samples at 120 BPM / 960 PPQ)
    // so realtime TimelineEngine and OfflineRenderer receive the exact same clip transient.
    auto snapshot = clipSnapshot(clip);
    snapshot.graph.tracks.front().audioClips.front().startTick = 16;

    // Act: the same range plays in blocks of every supported size, then fixed.
    const auto render = [&](const std::vector<int>& blocks) {
        TimelineEngine engine;
        juce::String error;
        EXPECT_TRUE(
            loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
            << error;
        EXPECT_TRUE(engine.play());
        std::vector<float> left(4096, 0.0f);
        for (std::size_t offset = 0, index = 0; offset < left.size(); ++index) {
            const auto count =
                std::min<std::size_t>(blocks[index % blocks.size()], left.size() - offset);
            std::vector<float> right(count, 0.0f);
            const std::array<float*, 2> channels{left.data() + offset, right.data()};
            engine.mix(channels.data(), 2, static_cast<int>(count));
            offset += count;
        }
        return left;
    };
    const auto varying = render({64, 128, 256, 512});
    const auto fixed = render({512});

    // Assert
    auto difference = 0.0;
    for (std::size_t index = 0; index < varying.size(); ++index)
        difference = std::max(difference, std::abs(static_cast<double>(varying[index]) -
                                                   static_cast<double>(fixed[index])));
    EXPECT_GT(std::abs(fixed[2000]), 0.01);
    EXPECT_LT(difference, 1.0e-5);
}

TEST(InternalEffectIntegrationTest, RendersTheSameOfflineOutputAtAnyBlockSize) {
    // Arrange
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("source.wav");
    ASSERT_TRUE(writeSineWave(clip, kSampleRate, 12'000, 1000.0, 0.5));
    // Start the clip after the 5 ms realtime transport fade-in (400 samples at 120 BPM / 960 PPQ)
    // so realtime TimelineEngine and OfflineRenderer receive the exact same clip transient.
    auto snapshot = clipSnapshot(clip);
    snapshot.graph.tracks.front().audioClips.front().startTick = 16;
    const auto render = [&](const int blockSize, const juce::String& name) {
        OfflineRenderer::Result result;
        juce::String error;
        const auto file = directory.get().getChildFile(name + ".wav");
        EXPECT_TRUE(renderTestSnapshot(snapshot.graph, formats, file, 0, kEndTick, kSampleRate,
                                       static_cast<std::uint32_t>(blockSize), false, result, error))
            << error;
        return readWaveform(file, formats, 24'000);
    };

    // Act
    const auto fine = render(64, "fine");
    const auto coarse = render(512, "coarse");
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
        << error;
    ASSERT_TRUE(engine.play());
    constexpr int kCompareFrames = 4096;
    const std::array<int, 4> liveBlocks{64, 128, 256, 512};
    std::vector<float> liveLeft(kCompareFrames, 0.0f);
    std::vector<float> liveRight(kCompareFrames, 0.0f);
    for (int offset = 0, index = 0; offset < kCompareFrames; ++index) {
        const auto count = std::min(liveBlocks[static_cast<std::size_t>(index) % liveBlocks.size()],
                                    kCompareFrames - offset);
        const std::array<float*, 2> channels{liveLeft.data() + offset, liveRight.data() + offset};
        engine.mix(channels.data(), 2, count);
        offset += count;
    }

    // Assert: offline matches across block sizes AND matches live TimelineEngine playback.
    auto difference = 0.0;
    for (std::size_t index = 0; index < fine.size(); ++index)
        difference = std::max(difference, std::abs(static_cast<double>(fine[index]) -
                                                   static_cast<double>(coarse[index])));
    EXPECT_GT(std::abs(fine[1000]), 0.01);
    EXPECT_LT(difference, 1.0e-5);

    auto liveVsOffline = 0.0;
    std::size_t maxIndex = 0;
    for (std::size_t index = 0; index < static_cast<std::size_t>(kCompareFrames); ++index) {
        const auto leftDiff =
            std::abs(static_cast<double>(liveLeft[index]) - static_cast<double>(coarse[index]));
        const auto rightDiff = std::abs(static_cast<double>(liveRight[index]) -
                                        static_cast<double>(coarse[24'000 + index]));
        const auto diff = std::max(leftDiff, rightDiff);
        if (diff > liveVsOffline) {
            liveVsOffline = diff;
            maxIndex = index;
        }
    }
    EXPECT_GT(std::abs(liveLeft[1000]), 0.01f);
    EXPECT_LT(liveVsOffline, 1.0e-5) << "at index=" << maxIndex << " live=" << liveLeft[maxIndex]
                                     << " offline=" << coarse[maxIndex];
}

TEST(InternalEffectIntegrationTest, AppliesMidGesturePreviewToTheCommittedGraph) {
    // Arrange
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("source.wav");
    ASSERT_TRUE(writeSineWave(clip, kSampleRate, 12'000, 1000.0, 0.5));
    auto snapshot = clipSnapshot(clip);
    snapshot.graph.tracks.front().effects = {
        nativeEffect("fx:trim", utilityType(), effects::test::defaultValues(utilityType()))};
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
        << error;
    ASSERT_TRUE(engine.play());
    const auto owner = EffectOwnerSpec{EffectOwnerKindSpec::track, "track:audio"};
    const auto renderPeak = [&engine] {
        std::vector<float> left(2048, 0.0f);
        std::vector<float> right(2048, 0.0f);
        for (int offset = 0; offset < 2048; offset += 256) {
            const std::array<float*, 2> channels{left.data() + offset, right.data() + offset};
            engine.mix(channels.data(), 2, 256);
        }
        auto peak = 0.0f;
        for (std::size_t index = 1536; index < left.size(); ++index)
            peak = std::max(peak, std::abs(left[index]));
        return peak;
    };
    const auto beforePeak = renderPeak();

    // Act
    auto values = effects::test::defaultValues(utilityType());
    values[effects::test::parameterIndex(utilityType(), "output_db")] = -12.0;
    const auto applied = engine.previewInternalEffectParams(owner, "fx:trim", values, error);
    const auto afterPeak = renderPeak();
    auto shortValues = values;
    shortValues.pop_back();
    const auto rejected = engine.previewInternalEffectParams(owner, "fx:trim", shortValues, error);
    juce::String unknownError;
    const auto unknown =
        engine.previewInternalEffectParams(owner, "fx:missing", values, unknownError);

    // Assert
    EXPECT_TRUE(applied) << error;
    EXPECT_GT(beforePeak, 0.2f);
    EXPECT_NEAR(afterPeak / beforePeak, 0.2512f, 0.02f);
    EXPECT_FALSE(rejected);
    EXPECT_FALSE(unknown);
}

TEST(InternalEffectIntegrationTest, DrivesNativeParametersFromAutomationAtAnyBlockSize) {
    // Arrange: a linear lane ramps the output trim from unity to -24 dB.
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("source.wav");
    ASSERT_TRUE(writeSineWave(clip, kSampleRate, 12'000, 1000.0, 0.5));
    auto snapshot = clipSnapshot(clip);
    snapshot.graph.tracks.front().effects = {
        nativeEffect("fx:trim", utilityType(), effects::test::defaultValues(utilityType()))};
    const auto trimIndex = effects::test::parameterIndex(utilityType(), "output_db");
    const auto& trimSpec = effectSpec(utilityType()).parameters[trimIndex];
    snapshot.graph.automation = {
        {AutomationTargetKind::deviceParameter,
         "fx:trim",
         juce::String(trimSpec.id.data(), static_cast<int>(trimSpec.id.size())),
         AutomationInterpolationSpec::linear,
         {{0, 0.5}, {96, 0.0}}}};

    const auto mixWithBlocks = [&](const std::vector<int>& blocks) {
        TimelineEngine engine;
        juce::String error;
        EXPECT_TRUE(
            loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
            << error;
        EXPECT_TRUE(engine.play());
        std::vector<float> left(4096, 0.0f);
        for (std::size_t offset = 0, index = 0; offset < left.size(); ++index) {
            const auto count =
                std::min<std::size_t>(blocks[index % blocks.size()], left.size() - offset);
            std::vector<float> block(count, 0.0f);
            std::vector<float> right(count, 0.0f);
            const std::array<float*, 2> channels{block.data(), right.data()};
            engine.mix(channels.data(), 2, static_cast<int>(count));
            std::copy(block.begin(), block.end(),
                      left.begin() + static_cast<std::ptrdiff_t>(offset));
            offset += count;
        }
        return left;
    };

    // Act
    const auto fine = mixWithBlocks({64});
    const auto coarse = mixWithBlocks({512});

    // Assert: the ramp is audible, and it does not depend on the block size.
    const auto peak = [](const std::vector<float>& samples, const std::size_t begin,
                         const std::size_t end) {
        auto result = 0.0f;
        for (auto index = begin; index < end; ++index)
            result = std::max(result, std::abs(samples[index]));
        return result;
    };
    EXPECT_GT(peak(fine, 0, 512), 2.0f * peak(fine, 3584, 4096));
    auto difference = 0.0;
    for (std::size_t index = 0; index < fine.size(); ++index)
        difference = std::max(difference, std::abs(static_cast<double>(fine[index]) -
                                                   static_cast<double>(coarse[index])));
    EXPECT_LT(difference, 1.0e-5);
}

TEST(InternalEffectIntegrationTest, PlaysANativeEffectThroughTheRig) {
    // Arrange
    RigEngine engine;
    juce::String error;
    auto values = effects::test::defaultValues(eqType());
    values[effects::test::parameterIndex(eqType(), "band3_gain_db")] = 6.0;
    const RigProjectionSpec projection{
        "rig-1", 1, 0, 0.0, {nativeEffect("fx:eq", eqType(), std::move(values))}};
    ASSERT_TRUE(engine.install(projection, kSampleRate, kMaximumBlockSize, error)) << error;
    ASSERT_TRUE(engine.monitorsInput());

    // Act: a 1 kHz sine plays through the boosted band.
    std::vector<float> input(4096);
    for (std::size_t index = 0; index < input.size(); ++index)
        input[index] =
            static_cast<float>(0.25 * std::sin(2.0 * std::numbers::pi * 1000.0 *
                                               static_cast<double>(index) / kSampleRate));
    std::vector<float> left(input.size(), 0.0f);
    std::vector<float> right(input.size(), 0.0f);
    for (std::size_t offset = 0; offset < input.size(); offset += 256) {
        const std::array<const float*, 1> inputs{input.data() + offset};
        const std::array<float*, 2> outputs{left.data() + offset, right.data() + offset};
        engine.mix(inputs.data(), 1, outputs.data(), 2, 256, kSampleRate);
    }

    // Assert: the band adds 6 dB on both channels.
    const auto gain = effects::test::steadyGainDecibels(input, left, kSampleRate, 1000.0, 2048);
    EXPECT_NEAR(gain, 6.0, 0.2);
    EXPECT_NEAR(left[4095], right[4095], 1.0e-6);
}

}  // namespace
}  // namespace riffra
