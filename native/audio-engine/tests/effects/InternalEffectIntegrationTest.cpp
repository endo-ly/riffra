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
#include "plugins/PluginChain.h"
#include "support/TimelineTestSupport.h"

namespace riffra {
namespace {

using effects::test::effectSpec;
using effects::test::nativeEffect;

constexpr std::uint32_t kSampleRate = 48'000;
constexpr int kMaximumBlockSize = 512;
constexpr std::uint64_t kEndTick = 960;

const auto kEqType = effects::test::effectType(effects::InternalEffectKind::eq);
const auto kCompressorType = effects::test::effectType(effects::InternalEffectKind::compressor);
const auto kUtilityType = effects::test::effectType(effects::InternalEffectKind::utility);
const auto kFilterType = effects::test::effectType(effects::InternalEffectKind::filter);
const auto kDelayType = effects::test::effectType(effects::InternalEffectKind::delay);
const auto kPhaserType = effects::test::effectType(effects::InternalEffectKind::phaser);
const auto kFlangerType = effects::test::effectType(effects::InternalEffectKind::flanger);
const auto kClipperType = effects::test::effectType(effects::InternalEffectKind::clipper);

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

/// Writes a stereo float wave holding one impulse at `impulseFrame`.
bool writeImpulseWave(const juce::File& file, const double sampleRate, const int frames,
                      const int impulseFrame, const float amplitude) {
    juce::WavAudioFormat wav;
    std::unique_ptr<juce::OutputStream> stream(file.createOutputStream());
    if (stream == nullptr) return false;
    auto writer = wav.createWriterFor(
        stream, juce::AudioFormatWriterOptions()
                    .withSampleRate(sampleRate)
                    .withNumChannels(2)
                    .withBitsPerSample(32)
                    .withSampleFormat(juce::AudioFormatWriterOptions::SampleFormat::floatingPoint));
    if (writer == nullptr) return false;
    juce::AudioBuffer<float> buffer(2, frames);
    buffer.clear();
    buffer.setSample(0, impulseFrame, amplitude);
    buffer.setSample(1, impulseFrame, amplitude);
    if (!writer->writeFromAudioSampleBuffer(buffer, 0, frames)) return false;
    writer->flush();
    return true;
}

/// One clip that plays `file` from the timeline start.
AudioClipSpec audioClip(const juce::String& id, const juce::File& file, const int frames) {
    AudioClipSpec spec;
    spec.id = id;
    spec.path = file.getFullPathName();
    spec.sourceSampleRate = kSampleRate;
    spec.sourceStartFrame = 0;
    spec.sourceEndFrame = static_cast<std::uint64_t>(frames);
    spec.durationFrames = static_cast<std::uint64_t>(frames);
    spec.durationSampleRate = kSampleRate;
    return spec;
}

/// Largest absolute sample inside `radius` frames of `center`.
float peakInWindow(const std::vector<float>& samples, const int center, const int radius) {
    auto peak = 0.0f;
    const auto first = std::max(0, center - radius);
    const auto last = std::min(static_cast<int>(samples.size()), center + radius);
    for (auto index = first; index < last; ++index) peak = std::max(peak, std::abs(samples[index]));
    return peak;
}

/// The three foundation effects in one chain, each with a non-default setting.
std::vector<EffectDeviceSpec> foundationChain() {
    auto eq = effects::test::defaultValues(kEqType);
    eq[effects::test::parameterIndex(kEqType, "band3_gain_db")] = 6.0;
    eq[effects::test::parameterIndex(kEqType, "hpf_enabled")] = 1.0;
    eq[effects::test::parameterIndex(kEqType, "hpf_hz")] = 90.0;
    auto compressor = effects::test::defaultValues(kCompressorType);
    compressor[effects::test::parameterIndex(kCompressorType, "threshold_db")] = -30.0;
    compressor[effects::test::parameterIndex(kCompressorType, "ratio")] = 4.0;
    auto utility = effects::test::defaultValues(kUtilityType);
    utility[effects::test::parameterIndex(kUtilityType, "width")] = 140.0;
    return {nativeEffect("fx:eq", kEqType, std::move(eq)),
            nativeEffect("fx:compressor", kCompressorType, std::move(compressor)),
            nativeEffect("fx:utility", kUtilityType, std::move(utility))};
}

TimelineSnapshotSpec clipSnapshot(const juce::File& clip) {
    auto snapshot = makeTestSnapshot();
    auto track = makeAudioTrack("track:audio");
    track.panLaw = "unityCenterStereo";
    track.effects = foundationChain();
    auto spec = audioClip("clip:source", clip, 12'000);
    spec.fadeShape = FadeShapeSpec::linear;
    track.audioClips.push_back(std::move(spec));
    snapshot.graph.tracks.push_back(std::move(track));
    return snapshot;
}

effects::test::StereoBuffer readWaveform(const juce::File& file, juce::AudioFormatManager& formats,
                                         const int frames) {
    auto reader = std::unique_ptr<juce::AudioFormatReader>(formats.createReaderFor(file));
    juce::AudioBuffer<float> samples(2, frames);
    samples.clear();
    if (reader != nullptr) reader->read(&samples, 0, frames, 0, true, true);
    effects::test::StereoBuffer result(static_cast<std::size_t>(frames));
    std::copy_n(samples.getReadPointer(0), frames, result.left.begin());
    std::copy_n(samples.getReadPointer(1), frames, result.right.begin());
    return result;
}

TEST(InternalEffectIntegrationTest, KeepsTheOutputIndependentOfTheBlockSize) {
    // Arrange
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("source.wav");
    ASSERT_TRUE(writeSineWave(clip, kSampleRate, 12'000, 1000.0, 0.5));
    const auto snapshot = clipSnapshot(clip);

    // Act: the same range plays in blocks of every supported size, then fixed.
    const auto render = [&](const std::vector<int>& blocks) {
        TimelineEngine engine(/*offline=*/true);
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
    const auto snapshot = clipSnapshot(clip);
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
    TimelineEngine engine(/*offline=*/true);
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
        << error;
    ASSERT_TRUE(engine.play());
    constexpr int kCompareFrames = 8192;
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
    auto difference = effects::test::maximumDifference(fine, coarse);
    EXPECT_GT(std::abs(fine.left[1000]), 0.01);
    EXPECT_LT(difference, 1.0e-5);

    effects::test::StereoBuffer live(kCompareFrames);
    std::copy(liveLeft.begin(), liveLeft.end(), live.left.begin());
    std::copy(liveRight.begin(), liveRight.end(), live.right.begin());
    auto liveVsOffline = 0.0;
    std::size_t maxIndex = 0;
    for (std::size_t index = 0; index < static_cast<std::size_t>(kCompareFrames); ++index) {
        const auto diff =
            std::max(std::abs(static_cast<double>(live.left[index]) - coarse.left[index]),
                     std::abs(static_cast<double>(live.right[index]) - coarse.right[index]));
        if (diff > liveVsOffline) {
            liveVsOffline = diff;
            maxIndex = index;
        }
    }
    EXPECT_GT(std::abs(live.left[1000]), 0.01f);
    EXPECT_LT(liveVsOffline, 1.0e-5) << "at index=" << maxIndex << " live=" << live.left[maxIndex]
                                     << " offline=" << coarse.left[maxIndex];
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
        nativeEffect("fx:trim", kUtilityType, effects::test::defaultValues(kUtilityType))};
    TimelineEngine engine(/*offline=*/true);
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
    auto values = effects::test::defaultValues(kUtilityType);
    values[effects::test::parameterIndex(kUtilityType, "output_db")] = -12.0;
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
        nativeEffect("fx:trim", kUtilityType, effects::test::defaultValues(kUtilityType))};
    const auto trimIndex = effects::test::parameterIndex(kUtilityType, "output_db");
    const auto& trimSpec = effectSpec(kUtilityType).parameters[trimIndex];
    snapshot.graph.automation = {
        {AutomationTargetKind::deviceParameter,
         "fx:trim",
         juce::String(trimSpec.id.data(), static_cast<int>(trimSpec.id.size())),
         AutomationInterpolationSpec::linear,
         {{0, 0.5}, {96, 0.0}}}};

    const auto mixWithBlocks = [&](const std::vector<int>& blocks) {
        TimelineEngine engine(/*offline=*/true);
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
    auto values = effects::test::defaultValues(kEqType);
    values[effects::test::parameterIndex(kEqType, "band3_gain_db")] = 6.0;
    const RigProjectionSpec projection{
        "rig-1", 1, 0, 0.0, {nativeEffect("fx:eq", kEqType, std::move(values))}};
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

TEST(InternalEffectIntegrationTest, AlignsAFilterChainToTheTimelineWhenBypassed) {
    // Arrange: three tracks play the same impulse, one through the filter, one
    // through the bypassed filter, and one without any effect.
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("impulse.wav");
    constexpr int kFrames = 4000;
    constexpr int kImpulseFrame = 100;
    constexpr float kImpulse = 0.25f;
    ASSERT_TRUE(writeImpulseWave(clip, kSampleRate, kFrames, kImpulseFrame, kImpulse));
    const auto filterValues = effects::test::valuesWith(kFilterType, {{"mix", 0.0}});
    const auto trimValues = effects::test::defaultValues(kUtilityType);
    auto snapshot = makeTestSnapshot();
    const auto addTrack = [&](const juce::String& id, std::vector<EffectDeviceSpec> effects) {
        auto track = makeAudioTrack(id);
        track.panLaw = "unityCenterStereo";
        track.effects = std::move(effects);
        track.audioClips.push_back(audioClip("clip:" + id, clip, kFrames));
        snapshot.graph.tracks.push_back(std::move(track));
    };
    addTrack("track:plain", {});
    addTrack("track:filtered", {nativeEffect("fx:filter", kFilterType, filterValues),
                                nativeEffect("fx:trim", kUtilityType, trimValues)});
    addTrack("track:bypassed", {nativeEffect("fx:filter", kFilterType, filterValues, true),
                                nativeEffect("fx:trim", kUtilityType, trimValues)});
    struct RenderedPeak final {
        float amplitude = 0.0f;
        std::size_t index = 0;
        float residual = 0.0f;
        std::uint64_t latency = 0;
    };
    const auto render = [&](const TimelineSnapshotSpec& graph) {
        TimelineEngine engine(/*offline=*/true);
        juce::String error;
        EXPECT_TRUE(loadTestSnapshot(engine, graph, formats, kSampleRate, kMaximumBlockSize, error))
            << error;
        const auto status = engine.status();
        EXPECT_TRUE(status.graph.has_value());
        EXPECT_TRUE(engine.play());
        effects::test::StereoBuffer output(kFrames);
        for (int offset = 0; offset < kFrames; offset += 256) {
            const auto count = std::min(256, kFrames - offset);
            const std::array<float*, 2> channels{output.left.data() + offset,
                                                 output.right.data() + offset};
            engine.mix(channels.data(), 2, count);
        }
        RenderedPeak result;
        for (std::size_t index = 0; index < output.size(); ++index) {
            const auto magnitude =
                std::max(std::abs(output.left[index]), std::abs(output.right[index]));
            if (magnitude > result.amplitude) {
                result.amplitude = magnitude;
                result.index = index;
            }
        }
        for (std::size_t index = 0; index < output.size(); ++index)
            if (index != result.index)
                result.residual =
                    std::max(result.residual,
                             std::max(std::abs(output.left[index]), std::abs(output.right[index])));
        result.latency = status.graph->maximumLatencySamples;
        return result;
    };
    auto plainSnapshot = snapshot;
    plainSnapshot.graph.tracks.resize(1);

    // Act
    const auto alone = render(plainSnapshot);
    const auto combined = render(snapshot);

    // Assert: the graph latency aligns all three chains, so the impulses arrive
    // as one sample triple the amplitude of a single chain.
    EXPECT_EQ(alone.latency, 0u);
    ASSERT_GT(combined.latency, 0u);
    EXPECT_EQ(alone.index, static_cast<std::size_t>(kImpulseFrame));
    EXPECT_EQ(combined.index, static_cast<std::size_t>(kImpulseFrame) + combined.latency);
    EXPECT_LT(alone.residual, 1.0e-6f);
    EXPECT_LT(combined.residual, 1.0e-6f);
    EXPECT_GT(alone.amplitude, 0.0f);
    EXPECT_NEAR(combined.amplitude, 3.0f * alone.amplitude, 1.0e-4f);
}

TEST(InternalEffectIntegrationTest, FollowsATempoChangeThroughALatencyChain) {
    // Arrange: the tempo drops from 120 to 90 BPM while a tempo-synced effect
    // runs behind the filter's oversampling latency.
    struct LiveRender final {
        effects::test::StereoBuffer audio;
        std::uint64_t latency = 0;
    };
    constexpr std::uint64_t kTempoChangeTick = 480;
    constexpr std::uint64_t kRenderTicks = 3840;
    constexpr int kClipFrames = 128'000;
    constexpr int kRenderSamples = 130'000;
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("sync.wav");
    ASSERT_TRUE(writeSineWave(clip, kSampleRate, kClipFrames, 700.0, 0.4));
    for (const auto& type : {kDelayType, kPhaserType, kFlangerType}) {
        SCOPED_TRACE(effects::test::effectName(type));
        auto snapshot = makeTestSnapshot();
        snapshot.graph.timebase.tempoChanges = {{0, 120.0}, {kTempoChangeTick, 90.0}};
        auto track = makeAudioTrack("track:sync");
        track.panLaw = "unityCenterStereo";
        track.effects.push_back(
            nativeEffect("fx:filter", kFilterType, effects::test::defaultValues(kFilterType)));
        track.effects.push_back(nativeEffect(
            "fx:sync", type,
            effects::test::valuesWith(type, {{"sync", 1.0},
                                             {"note_division", effects::test::choiceForValue(
                                                                   type, "note_division", 1.0)}})));
        track.audioClips.push_back(audioClip("clip:sync", clip, kClipFrames));
        snapshot.graph.tracks.push_back(std::move(track));

        const auto render = [&](const std::vector<int>& blocks) {
            TimelineEngine engine(/*offline=*/true);
            juce::String error;
            EXPECT_TRUE(
                loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
                << error;
            const auto status = engine.status();
            EXPECT_TRUE(status.graph.has_value());
            EXPECT_TRUE(engine.play());
            LiveRender result{effects::test::StereoBuffer(kRenderSamples),
                              status.graph->maximumLatencySamples};
            for (std::size_t offset = 0, index = 0; offset < result.audio.size(); ++index) {
                const auto count = std::min<std::size_t>(blocks[index % blocks.size()],
                                                         result.audio.size() - offset);
                const std::array<float*, 2> channels{result.audio.left.data() + offset,
                                                     result.audio.right.data() + offset};
                engine.mix(channels.data(), 2, static_cast<int>(count));
                offset += count;
            }
            return result;
        };

        // Act
        const auto fine = render({64});
        const auto unaligned = render({441});
        const auto coarse = render({512});
        OfflineRenderer::Result rendered;
        juce::String error;
        const auto file = directory.get().getChildFile("render.wav");
        ASSERT_TRUE(renderTestSnapshot(snapshot.graph, formats, file, 0, kRenderTicks, kSampleRate,
                                       kMaximumBlockSize, false, rendered, error))
            << error;
        const auto offline = readWaveform(file, formats, static_cast<int>(rendered.frames));

        // Assert: the block size never matters, and the live stream is the offline
        // render shifted by the latency the graph reports.
        EXPECT_LT(effects::test::maximumDifference(fine.audio, coarse.audio), 1.0e-5);
        EXPECT_LT(effects::test::maximumDifference(unaligned.audio, coarse.audio), 1.0e-5);
        ASSERT_GT(coarse.latency, 0u);
        const auto latency = static_cast<std::size_t>(coarse.latency);
        auto difference = 0.0f;
        auto compared = std::size_t{0};
        for (std::size_t index = 0; index + latency < coarse.audio.size() && index < offline.size();
             ++index) {
            difference = std::max(
                difference,
                std::max(std::abs(coarse.audio.left[index + latency] - offline.left[index]),
                         std::abs(coarse.audio.right[index + latency] - offline.right[index])));
            ++compared;
        }
        EXPECT_GT(compared, 100'000u);
        EXPECT_GT(offline.peak(), 0.05f);
        EXPECT_LT(difference, 1.0e-5f);
    }
}

TEST(InternalEffectIntegrationTest, KeepsALongReturnEchoAcrossIdleSuspension) {
    // Arrange: a click reaches only the return bus, whose delay echoes it one
    // whole note later at 90 BPM. The echo arrives after the bus would suspend.
    constexpr std::uint64_t kRenderTicks = 5760;
    constexpr int kRenderSamples = 192'000;
    constexpr int kClipFrames = 48'000;
    // The click stays inside the first read-ahead chunk primed before playback.
    constexpr int kClickFrame = 1024;
    constexpr float kClick = 0.5f;
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("click.wav");
    ASSERT_TRUE(writeImpulseWave(clip, kSampleRate, kClipFrames, kClickFrame, kClick));
    auto snapshot = makeTestSnapshot();
    snapshot.graph.timebase.tempoChanges = {{0, 90.0}};
    auto source = makeAudioTrack("track:click");
    source.panLaw = "unityCenterStereo";
    source.outputBusId = "bus:dry";
    source.audioClips.push_back(audioClip("clip:click", clip, kClipFrames));
    snapshot.graph.tracks.push_back(std::move(source));
    const auto echoValues = effects::test::valuesWith(
        kDelayType,
        {{"sync", 1.0},
         {"note_division", effects::test::choiceForValue(kDelayType, "note_division", 4.0)},
         {"feedback", 50.0},
         {"mix", 100.0}});
    snapshot.graph.mixer.buses = {
        {"bus:dry", MixBusKindSpec::group, 0.0, 0.0, "unityCenterStereo", true, false, {}},
        {"bus:echo",
         MixBusKindSpec::returnBus,
         0.0,
         0.0,
         "unityCenterStereo",
         false,
         false,
         {nativeEffect("fx:echo", kDelayType, echoValues)}}};
    snapshot.graph.mixer.sends = {
        {"send:echo", "track:click", "bus:echo", 0.0, SendPositionSpec::postFader, true}};

    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
        << error;

    // Act: the realtime graph suspends idle channels, the render does not.
    ASSERT_TRUE(engine.play());
    effects::test::StereoBuffer live(kRenderSamples);
    const std::array<int, 4> blocks{64, 441, 512, 512};
    for (std::size_t offset = 0, index = 0; offset < live.size(); ++index) {
        const auto count =
            std::min<std::size_t>(blocks[index % blocks.size()], live.size() - offset);
        const std::array<float*, 2> channels{live.left.data() + offset, live.right.data() + offset};
        engine.mix(channels.data(), 2, static_cast<int>(count));
        offset += count;
    }
    OfflineRenderer::Result rendered;
    juce::String renderError;
    const auto file = directory.get().getChildFile("echo.wav");
    ASSERT_TRUE(renderTestSnapshot(snapshot.graph, formats, file, 0, kRenderTicks, kSampleRate,
                                   kMaximumBlockSize, false, rendered, renderError))
        << renderError;
    const auto offline = readWaveform(file, formats, static_cast<int>(rendered.frames));

    // Assert: the whole note echo is still there, and the live output equals the
    // offline render of the same graph.
    const auto echoFrame =
        kClickFrame + static_cast<int>(std::lround(4.0 * 60.0 / 90.0 * kSampleRate));
    ASSERT_GT(offline.size(), static_cast<std::size_t>(echoFrame + 1000));
    ASSERT_GT(live.size(), static_cast<std::size_t>(echoFrame + 1000));
    EXPECT_GT(peakInWindow(offline.left, echoFrame, 100), 0.01f);
    EXPECT_GT(peakInWindow(live.left, echoFrame, 100), 0.01f);
    EXPECT_GT(peakInWindow(live.right, echoFrame, 100), 0.01f);
    // Nothing reaches the master before the echo: the dry click is muted and the
    // return bus emits only its wet signal.
    EXPECT_LT(peakInWindow(live.left, echoFrame / 2, echoFrame / 2 - 1000), 1.0e-6f);
    auto difference = 0.0f;
    auto maxIndex = std::size_t{0};
    for (std::size_t index = 0; index < offline.size(); ++index) {
        const auto diff = std::max(std::abs(live.left[index] - offline.left[index]),
                                   std::abs(live.right[index] - offline.right[index]));
        if (diff > difference) {
            difference = diff;
            maxIndex = index;
        }
    }
    EXPECT_LT(difference, 1.0e-6f) << "at index=" << maxIndex << " live=" << live.left[maxIndex]
                                   << " offline=" << offline.left[maxIndex];
}

TEST(InternalEffectIntegrationTest, ExportsProcessedTakesAtTheProjectTempo) {
    // Arrange: a quarter note delay at 90 BPM echoes one beat later.
    constexpr int kBlockSamples = 512;
    constexpr int kRecordedSamples = 80'000;
    constexpr int kImpulseFrame = 100;
    constexpr float kImpulse = 0.25f;
    const auto beatSeconds = 60.0 / 90.0;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    auto snapshot = makeTestSnapshot();
    snapshot.graph.timebase.tempoChanges = {{0, 90.0}};
    auto track = makeAudioTrack("track:echo");
    track.armed = true;
    track.audioInput = AudioInputSpec{0};
    track.effects.push_back(nativeEffect(
        "fx:echo", kDelayType,
        effects::test::valuesWith(
            kDelayType,
            {{"sync", 1.0},
             {"note_division", effects::test::choiceForValue(kDelayType, "note_division", 1.0)},
             {"feedback", 50.0},
             {"mix", 100.0}})));
    snapshot.graph.tracks.push_back(std::move(track));
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, kSampleRate, kBlockSamples, error))
        << error;
    test::TemporaryDirectory directory;
    LoopDataCaptureSink captureSink(directory.get());
    ASSERT_TRUE(engine.setRecordingSink(&captureSink));
    ASSERT_EQ(engine.startRecording(0, error), RealtimeRequest::accepted) << error;
    int captureOffset = 0;
    int captureSamples = 0;
    ASSERT_TRUE(TimelineEngineTestPeer::recordingWindow(engine, kRecordedSamples, captureOffset,
                                                        captureSamples));
    ASSERT_EQ(captureOffset, 0);
    ASSERT_EQ(captureSamples, kRecordedSamples);
    std::vector<float> input(kBlockSamples, 0.0f);
    std::vector<float> left(kBlockSamples, 0.0f);
    std::vector<float> right(kBlockSamples, 0.0f);

    // Act
    for (int offset = 0; offset < kRecordedSamples; offset += kBlockSamples) {
        const auto count = std::min(kBlockSamples, kRecordedSamples - offset);
        std::fill(input.begin(), input.end(), 0.0f);
        if (offset <= kImpulseFrame && kImpulseFrame < offset + count)
            input[static_cast<std::size_t>(kImpulseFrame - offset)] = kImpulse;
        const std::array<const float*, 1> inputs{input.data()};
        const std::array<float*, 2> outputs{left.data(), right.data()};
        engine.mix(inputs.data(), 1, outputs.data(), 2, count);
    }
    ASSERT_TRUE(finalizeCapturedRecording(engine, error)) << error;
    engine.clearRecordingSink();

    // Assert: the processed take carries the echo at the recorded beat.
    const auto beatFrames = static_cast<int>(std::lround(beatSeconds * kSampleRate));
    ASSERT_GT(captureSink.processedLeft.size(),
              static_cast<std::size_t>(kImpulseFrame + beatFrames + 100));
    EXPECT_GT(peakInWindow(captureSink.processedLeft, kImpulseFrame + beatFrames, 100), 0.02f);
    EXPECT_GT(peakInWindow(captureSink.processedRight, kImpulseFrame + beatFrames, 100), 0.02f);
}

TEST(InternalEffectIntegrationTest, AlignsAClipperChainToTheTimelineWhenBypassed) {
    // Arrange: three tracks play the same impulse, one plain, one through the
    // clipper, and one through the bypassed clipper.
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("impulse.wav");
    constexpr int kFrames = 4000;
    constexpr int kImpulseFrame = 100;
    constexpr float kImpulse = 0.25f;
    ASSERT_TRUE(writeImpulseWave(clip, kSampleRate, kFrames, kImpulseFrame, kImpulse));
    const auto clipperValues = effects::test::defaultValues(kClipperType);
    const auto clipperLatency = static_cast<std::uint64_t>(
        effects::test::makeRuntime(kClipperType, kSampleRate, kMaximumBlockSize)->latencySamples());
    const auto render = [&](const std::vector<EffectDeviceSpec>& effects) {
        auto snapshot = makeTestSnapshot();
        auto track = makeAudioTrack("track:audio");
        track.panLaw = "unityCenterStereo";
        track.effects = effects;
        track.audioClips.push_back(audioClip("clip:source", clip, kFrames));
        snapshot.graph.tracks.push_back(std::move(track));
        TimelineEngine engine(/*offline=*/true);
        juce::String error;
        EXPECT_TRUE(
            loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
            << error;
        const auto status = engine.status();
        EXPECT_TRUE(status.graph.has_value());
        EXPECT_TRUE(engine.play());
        effects::test::StereoBuffer output(kFrames);
        for (int offset = 0; offset < kFrames; offset += 256) {
            const auto count = std::min(256, kFrames - offset);
            const std::array<float*, 2> channels{output.left.data() + offset,
                                                 output.right.data() + offset};
            engine.mix(channels.data(), 2, count);
        }
        auto peakIndex = std::size_t{0};
        auto peak = 0.0f;
        for (std::size_t index = 0; index < output.size(); ++index) {
            const auto magnitude =
                std::max(std::abs(output.left[index]), std::abs(output.right[index]));
            if (magnitude > peak) {
                peak = magnitude;
                peakIndex = index;
            }
        }
        return std::tuple{peak, peakIndex, status.graph->maximumLatencySamples};
    };

    // Act
    const auto [plainPeak, plainIndex, plainLatency] = render({});
    const auto [wetPeak, wetIndex, wetLatency] =
        render({nativeEffect("fx:clipper", kClipperType, clipperValues)});
    const auto [bypassedPeak, bypassedIndex, bypassedLatency] =
        render({nativeEffect("fx:clipper", kClipperType, clipperValues, true)});

    // Assert: the clipper reports its latency and both the wet and
    // the bypassed paths land exactly there; bypass passes the dry signal.
    EXPECT_EQ(plainLatency, 0u);
    EXPECT_EQ(plainIndex, static_cast<std::size_t>(kImpulseFrame));
    EXPECT_EQ(wetLatency, clipperLatency);
    EXPECT_EQ(wetIndex, static_cast<std::size_t>(kImpulseFrame) + clipperLatency);
    EXPECT_EQ(bypassedLatency, clipperLatency);
    EXPECT_EQ(bypassedIndex, static_cast<std::size_t>(kImpulseFrame) + clipperLatency);
    EXPECT_GT(plainPeak, 0.0f);
    EXPECT_NEAR(bypassedPeak, plainPeak, 1.0e-6f);
    EXPECT_GT(wetPeak, 0.0f);
}

TEST(InternalEffectIntegrationTest, ReplacesOnlyTheNativeDeviceWhenItsModeChanges) {
    // Arrange: every mode-carrying kind between two adjacent VST3 devices.
    const auto pluginDevice = [](const juce::String& id) {
        return Vst3EffectSpec{id, RIFFRA_TEST_EFFECT_BUNDLE_PATH, {}};
    };
    constexpr double kChainSampleRate = kSampleRate;
    constexpr int kChainBlockSize = 64;
    const std::vector<std::pair<effects::InternalEffectType, effects::InternalEffectType>> swaps{
        {{effects::InternalEffectKind::compressor, effects::InternalEffectMode::clean},
         {effects::InternalEffectKind::compressor, effects::InternalEffectMode::character}},
        {{effects::InternalEffectKind::saturator, effects::InternalEffectMode::tape},
         {effects::InternalEffectKind::saturator, effects::InternalEffectMode::drive}},
        {{effects::InternalEffectKind::saturator, effects::InternalEffectMode::drive},
         {effects::InternalEffectKind::saturator, effects::InternalEffectMode::wavefold}},
        {{effects::InternalEffectKind::reverb, effects::InternalEffectMode::plate},
         {effects::InternalEffectKind::reverb, effects::InternalEffectMode::ambient}}};
    for (const auto& [from, to] : swaps) {
        const auto fromType = effects::test::projectedType(from);
        const auto toType = effects::test::projectedType(to);
        SCOPED_TRACE(effects::test::effectName(fromType) + " -> " +
                     effects::test::effectName(toType));
        PluginChain prepared;
        juce::String error;
        ASSERT_TRUE(prepared.load(
            {pluginDevice("fx:first"),
             nativeEffect("fx:native", fromType, effects::test::defaultValues(fromType)),
             pluginDevice("fx:second")},
            {}, kChainSampleRate, kChainBlockSize, PluginProcessingMode::realtime, error, "test"))
            << error;
        auto* const first = prepared.findDevice("fx:first");
        auto* const second = prepared.findDevice("fx:second");
        ASSERT_NE(first, nullptr);
        ASSERT_NE(second, nullptr);
        const auto firstLoads = first->status().loadCount;
        const auto secondLoads = second->status().loadCount;
        ASSERT_NE(prepared.findInternalEffect("fx:native"), nullptr);

        // Act: the device keeps its id but runs another mode of the same kind.
        const std::vector<EffectDeviceSpec> changedProjection{
            pluginDevice("fx:first"),
            nativeEffect("fx:native", toType, effects::test::defaultValues(toType)),
            pluginDevice("fx:second")};
        PluginChain next;
        ASSERT_TRUE(next.load(changedProjection, {}, kChainSampleRate, kChainBlockSize,
                              PluginProcessingMode::realtime, error, "test", {}, {}, nullptr,
                              {&prepared}))
            << error;
        ASSERT_TRUE(next.adopt(changedProjection)) << error;

        // Assert: neither adjacent plugin reloads, and the native device now
        // runs the new mode.
        EXPECT_EQ(next.findDevice("fx:first"), first);
        EXPECT_EQ(next.findDevice("fx:second"), second);
        EXPECT_EQ(first->status().loadCount, firstLoads);
        EXPECT_EQ(second->status().loadCount, secondLoads);
        const auto* const runtime = next.findInternalEffect("fx:native");
        ASSERT_NE(runtime, nullptr);
        EXPECT_EQ(runtime->catalog().type.kind, to.kind);
        EXPECT_EQ(runtime->catalog().type.mode, to.mode);
    }
}

TEST(InternalEffectIntegrationTest, KeepsAReverbTailAcrossIdleSuspension) {
    // Arrange: a click reaches only the return bus, whose reverb tail must
    // survive long after the bus input goes silent.
    constexpr std::uint64_t kRenderTicks = 5760;
    constexpr int kRenderSamples = 192'000;
    constexpr int kClipFrames = 48'000;
    constexpr int kClickFrame = 1024;
    constexpr float kClick = 0.5f;
    test::TemporaryDirectory directory;
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    const auto clip = directory.get().getChildFile("click.wav");
    ASSERT_TRUE(writeImpulseWave(clip, kSampleRate, kClipFrames, kClickFrame, kClick));
    for (const auto mode :
         {effects::InternalEffectMode::plate, effects::InternalEffectMode::ambient}) {
        const auto type = effects::test::projectedType({effects::InternalEffectKind::reverb, mode});
        SCOPED_TRACE(effects::test::effectName(type));
        auto snapshot = makeTestSnapshot();
        snapshot.graph.timebase.tempoChanges = {{0, 90.0}};
        auto source = makeAudioTrack("track:click");
        source.panLaw = "unityCenterStereo";
        source.outputBusId = "bus:dry";
        source.audioClips.push_back(audioClip("clip:click", clip, kClipFrames));
        snapshot.graph.tracks.push_back(std::move(source));
        const auto reverbValues = effects::test::valuesWith(type, {{"mix", 100.0}});
        snapshot.graph.mixer.buses = {
            {"bus:dry", MixBusKindSpec::group, 0.0, 0.0, "unityCenterStereo", true, false, {}},
            {"bus:reverb",
             MixBusKindSpec::returnBus,
             0.0,
             0.0,
             "unityCenterStereo",
             false,
             false,
             {nativeEffect("fx:reverb", type, reverbValues)}}};
        snapshot.graph.mixer.sends = {
            {"send:reverb", "track:click", "bus:reverb", 0.0, SendPositionSpec::postFader, true}};

        TimelineEngine engine;
        juce::String error;
        ASSERT_TRUE(
            loadTestSnapshot(engine, snapshot, formats, kSampleRate, kMaximumBlockSize, error))
            << error;

        // Act: the realtime graph suspends idle channels, the render does not.
        ASSERT_TRUE(engine.play());
        effects::test::StereoBuffer live(kRenderSamples);
        const std::array<int, 4> blocks{64, 441, 512, 512};
        for (std::size_t offset = 0, index = 0; offset < live.size(); ++index) {
            const auto count =
                std::min<std::size_t>(blocks[index % blocks.size()], live.size() - offset);
            const std::array<float*, 2> channels{live.left.data() + offset,
                                                 live.right.data() + offset};
            engine.mix(channels.data(), 2, static_cast<int>(count));
            offset += count;
        }
        OfflineRenderer::Result rendered;
        juce::String renderError;
        const auto file = directory.get().getChildFile(
            juce::String("reverb-") +
            (mode == effects::InternalEffectMode::plate ? "plate" : "ambient") + ".wav");
        ASSERT_TRUE(renderTestSnapshot(snapshot.graph, formats, file, 0, kRenderTicks, kSampleRate,
                                       kMaximumBlockSize, false, rendered, renderError))
            << renderError;
        const auto offline = readWaveform(file, formats, static_cast<int>(rendered.frames));

        // Assert: the tail is still ringing a second after the click, nothing
        // arrives before the pre-delay, and live equals the offline render.
        ASSERT_GT(offline.size(), static_cast<std::size_t>(kClickFrame + 72'000));
        ASSERT_GT(live.size(), static_cast<std::size_t>(kClickFrame + 72'000));
        EXPECT_GT(peakInWindow(live.left, kClickFrame + 42'000, 30'000), 0.001f);
        EXPECT_GT(peakInWindow(live.right, kClickFrame + 42'000, 30'000), 0.001f);
        EXPECT_LT(peakInWindow(live.left, 700, 700), 1.0e-6f);
        auto difference = 0.0f;
        auto maxIndex = std::size_t{0};
        for (std::size_t index = 0; index < offline.size(); ++index) {
            const auto diff = std::max(std::abs(live.left[index] - offline.left[index]),
                                       std::abs(live.right[index] - offline.right[index]));
            if (diff > difference) {
                difference = diff;
                maxIndex = index;
            }
        }
        EXPECT_LT(difference, 1.0e-6f) << "at index=" << maxIndex << " live=" << live.left[maxIndex]
                                       << " offline=" << offline.left[maxIndex];
    }
}

TEST(InternalEffectIntegrationTest, ReportsGainReductionOfEveryEffectThatReducesTheLevel) {
    using effects::InternalEffectKind;
    using effects::InternalEffectMode;
    const auto character = effects::test::projectedType(
        {InternalEffectKind::compressor, InternalEffectMode::character});
    const auto gate = effects::test::effectType(InternalEffectKind::gate);
    const auto limiter = effects::test::effectType(InternalEffectKind::limiter);
    const std::vector<std::pair<InternalEffectTypeSpec, std::vector<double>>> cases{
        {character, effects::test::valuesWith(character, {{"pressure", 80.0}})},
        {gate, effects::test::valuesWith(gate, {{"threshold_db", 0.0}})},
        {limiter, effects::test::valuesWith(limiter, {{"boost_db", 12.0}})},
    };
    for (const auto& [type, values] : cases) {
        SCOPED_TRACE(effects::test::effectName(type));
        // Arrange: one effect under a loud steady input.
        constexpr double kChainSampleRate = kSampleRate;
        constexpr int kChainBlockSize = 64;
        PluginChain chain;
        juce::String error;
        ASSERT_TRUE(chain.load({nativeEffect("fx:dynamics", type, values)}, {}, kChainSampleRate,
                               kChainBlockSize, PluginProcessingMode::realtime, error, "test"))
            << error;

        // Act: render the loud sine until the meters report the settled reduction.
        const auto input = effects::test::sine(kChainBlockSize, kChainSampleRate, 1000.0, 0.9);
        std::array<float, kChainBlockSize> left{};
        std::array<float, kChainBlockSize> right{};
        const std::array<float*, 2> outputs{left.data(), right.data()};
        std::vector<InternalEffectMeter> meters;
        for (auto block = 0; block < 40; ++block) {
            const std::array<const float*, 2> inputs{input.left.data(), input.right.data()};
            chain.process(inputs.data(), 2, outputs.data(), 2, kChainBlockSize);
            meters = chain.consumeInternalEffectMeters();
        }

        // Assert: the meter carries negative peak and average reduction.
        ASSERT_EQ(meters.size(), 1u);
        EXPECT_EQ(meters.front().deviceId, juce::String("fx:dynamics"));
        EXPECT_LT(meters.front().peakDb, 0.0f);
        EXPECT_LT(meters.front().averageDb, 0.0f);
    }
}

}  // namespace
}  // namespace riffra
