#include <gtest/gtest.h>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <utility>
#include <vector>

#include "effects/InternalEffectTestSupport.h"

namespace riffra::effects {
namespace {

using test::StereoBuffer;

constexpr double kSampleRate = 48'000.0;
constexpr int kMaximumBlockSize = 512;
constexpr std::size_t kLength = 48'000;
/// Half width of the window one echo is measured in, in samples.
constexpr std::size_t kEchoWindow = 240;

InternalEffectTypeSpec delayType() {
    return test::projectedType({InternalEffectKind::delay, CompressorMode::clean});
}

std::vector<double> valuesWith(std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = test::defaultValues(delayType());
    for (const auto& [id, value] : overrides) values[test::parameterIndex(delayType(), id)] = value;
    return values;
}

/// Values of a delay whose loop is wide open, so a measurement shows the tap
/// position rather than the loop band.
std::vector<double> transparentLoop(
    std::initializer_list<std::pair<const char*, double>> overrides) {
    auto values = valuesWith({{"hp_hz", 20.0}, {"lp_hz", 20'000.0}});
    for (const auto& [id, value] : overrides) values[test::parameterIndex(delayType(), id)] = value;
    return values;
}

/// Timeline of one constant tempo.
TimelineTimebase tempoMap(const double bpm) {
    TimelineTimebase timebase;
    timebase.tempoChanges = {{0, bpm}};
    return timebase;
}

/// Loudest sample of one channel inside `[from, to)`.
std::pair<std::size_t, double> loudest(const std::vector<float>& samples, const std::size_t from,
                                       const std::size_t to) {
    auto peak = std::make_pair(std::min(from, samples.size()), 0.0);
    for (auto index = peak.first; index < std::min(to, samples.size()); ++index) {
        const auto magnitude = std::abs(static_cast<double>(samples[index]));
        if (magnitude > peak.second) peak = {index, magnitude};
    }
    return peak;
}

/// Loudest sample of one channel in the window around one echo time.
double echoPeak(const std::vector<float>& samples, const double seconds) {
    const auto centre = static_cast<std::size_t>(seconds * kSampleRate);
    return loudest(samples, centre - kEchoWindow, centre + kEchoWindow).second;
}

/// One range of a buffer, copied out.
StereoBuffer take(const StereoBuffer& source, const std::size_t offset, const std::size_t count) {
    StereoBuffer result(count);
    std::copy_n(source.left.begin() + static_cast<std::ptrdiff_t>(offset), count,
                result.left.begin());
    std::copy_n(source.right.begin() + static_cast<std::ptrdiff_t>(offset), count,
                result.right.begin());
    return result;
}

/// Writes a whole buffer into a range of a larger one.
void place(const StereoBuffer& source, StereoBuffer& destination, const std::size_t offset) {
    std::copy(source.left.begin(), source.left.end(),
              destination.left.begin() + static_cast<std::ptrdiff_t>(offset));
    std::copy(source.right.begin(), source.right.end(),
              destination.right.begin() + static_cast<std::ptrdiff_t>(offset));
}

TEST(DelayProcessorTest, PlacesTheEchoAtTheMusicalTime) {
    struct Case final {
        double bpm = 120.0;
        double sync = 1.0;
        double division = 8.0;
        double timeMs = 250.0;
        double expectedMs = 250.0;
    };
    // 1/8 is 250 ms at 120 BPM and 200 ms at 150 BPM, 1/4d is 750 ms, and a free
    // time of 400 ms ignores the tempo.
    for (const auto& testCase :
         {Case{}, Case{.bpm = 150.0, .expectedMs = 200.0},
          Case{.division = 4.0, .expectedMs = 750.0},
          Case{.bpm = 150.0, .sync = 0.0, .timeMs = 400.0, .expectedMs = 400.0}}) {
        SCOPED_TRACE(testCase.expectedMs);
        const auto timebase = tempoMap(testCase.bpm);
        const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
        auto effect = test::makeRuntime(delayType(), kSampleRate, kMaximumBlockSize,
                                        transparentLoop({{"mix", 100.0},
                                                         {"feedback", 0.0},
                                                         {"sync", testCase.sync},
                                                         {"note_division", testCase.division},
                                                         {"time_ms", testCase.timeMs}}));

        const auto output =
            test::render(*effect, test::unitImpulse(kLength), 256, {}, 0, &transport);

        const auto [index, magnitude] = loudest(output.left, 0, kLength);
        EXPECT_NEAR(static_cast<double>(index), testCase.expectedMs * 0.001 * kSampleRate, 2.0);
        EXPECT_GT(magnitude, 0.1);
    }
}

TEST(DelayProcessorTest, OffsetsTheRightChannel) {
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    auto effect = test::makeRuntime(
        delayType(), kSampleRate, kMaximumBlockSize,
        transparentLoop({{"mix", 100.0}, {"feedback", 0.0}, {"stereo_offset_ms", 10.0}}));

    const auto output = test::render(*effect, test::unitImpulse(kLength), 256, {}, 0, &transport);

    EXPECT_NEAR(static_cast<double>(loudest(output.left, 0, kLength).first), 0.25 * kSampleRate,
                2.0);
    EXPECT_NEAR(static_cast<double>(loudest(output.right, 0, kLength).first), 0.26 * kSampleRate,
                2.0);
}

TEST(DelayProcessorTest, MovesTheEchoToTheNewDivision) {
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    const auto initial = transparentLoop({{"mix", 100.0}, {"feedback", 0.0}});
    auto changed = initial;
    changed[test::parameterIndex(delayType(), "note_division")] = 5.0;
    auto effect = test::makeRuntime(delayType(), kSampleRate, kMaximumBlockSize, initial);
    auto input = test::silence(kLength);
    input.left[0] = input.right[0] = 1.0f;

    // The impulse is still 250 ms away when the division switches to 500 ms.
    auto output = StereoBuffer(kLength);
    constexpr std::size_t kChunk = 256;
    for (std::size_t offset = 0; offset < kLength; offset += kChunk) {
        if (offset == 2'560) effect->applyPreviewValues(changed);
        const auto count = std::min(kChunk, kLength - offset);
        const auto slice = take(input, offset, count);
        const auto rendered = test::render(*effect, slice, static_cast<int>(count), {},
                                           static_cast<std::int64_t>(offset), &transport);
        place(rendered, output, offset);
    }

    const auto [index, magnitude] = loudest(output.left, 0, kLength);
    EXPECT_NEAR(static_cast<double>(index), 0.5 * kSampleRate, 2.0);
    EXPECT_GT(magnitude, 0.1);
    // The dropped 250 ms tap leaves nothing at the old position.
    EXPECT_LT(echoPeak(output.left, 0.25), 1.0e-6);
}

TEST(DelayProcessorTest, AlternatesTheEchoesInPingPongRouting) {
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    const auto renderRouting = [&](const double routing) {
        auto effect = test::makeRuntime(
            delayType(), kSampleRate, kMaximumBlockSize,
            transparentLoop({{"mix", 100.0}, {"feedback", 50.0}, {"routing", routing}}));
        return test::render(*effect, test::unitImpulse(kLength), 256, {}, 0, &transport);
    };

    const auto stereo = renderRouting(0.0);
    const auto pingPong = renderRouting(1.0);

    // The stereo layout repeats on both channels.
    EXPECT_GT(echoPeak(stereo.left, 0.25), 0.1);
    EXPECT_GT(echoPeak(stereo.right, 0.25), 0.1);
    // The ping-pong layout hands each repeat to the other channel.
    EXPECT_GT(echoPeak(pingPong.left, 0.25), 0.1);
    EXPECT_LT(echoPeak(pingPong.right, 0.25), 0.01);
    EXPECT_GT(echoPeak(pingPong.right, 0.5), 0.02);
    EXPECT_LT(echoPeak(pingPong.left, 0.5), 0.01);
}

TEST(DelayProcessorTest, FiltersTheEchoWithTheLoopBand) {
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    const auto level = [&](const double hz, const double highPass, const double lowPass) {
        auto effect = test::makeRuntime(
            delayType(), kSampleRate, kMaximumBlockSize,
            valuesWith(
                {{"mix", 100.0}, {"feedback", 0.0}, {"hp_hz", highPass}, {"lp_hz", lowPass}}));
        const auto input = test::sine(kLength, kSampleRate, hz, 0.5);
        const auto output = test::render(*effect, input, 256, {}, 0, &transport);
        // Only the echo is left after the first 250 ms, so the level inside the
        // second half of the buffer shows what the loop band passed.
        return test::decibels(
            test::magnitudeAt(output.left, kSampleRate, hz, kLength / 2 + 1'000, kLength));
    };

    EXPECT_LT(level(100.0, 2'000.0, 20'000.0), level(100.0, 20.0, 20'000.0) - 20.0);
    EXPECT_LT(level(4'000.0, 20.0, 500.0), level(4'000.0, 20.0, 20'000.0) - 20.0);
}

TEST(DelayProcessorTest, DucksTheEchoWhileTheInputPlays) {
    auto input = test::sine(kLength, kSampleRate, 1'000.0, 0.5);
    const auto burst = static_cast<std::size_t>(0.2 * kSampleRate);
    for (std::size_t index = burst; index < kLength; ++index) {
        input.left[index] = 0.0f;
        input.right[index] = 0.0f;
    }
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    const auto renderDucking = [&](const double ducking) {
        auto effect =
            test::makeRuntime(delayType(), kSampleRate, kMaximumBlockSize,
                              valuesWith({{"mix", 50.0}, {"feedback", 0.0}, {"ducking", ducking}}));
        return test::render(*effect, input, 256, {}, 0, &transport);
    };

    const auto plain = renderDucking(0.0);
    const auto ducked = renderDucking(100.0);

    // The dry side of the blend is untouched while the input plays.
    for (std::size_t index = 0; index < burst - kEchoWindow; ++index)
        EXPECT_EQ(plain.left[index], ducked.left[index]);
    // The echo that arrives while the detector is still open is attenuated.
    const auto echoBegin = static_cast<std::size_t>(0.25 * kSampleRate) + 1'000;
    const auto echoEnd = static_cast<std::size_t>(0.45 * kSampleRate);
    EXPECT_LT(test::magnitudeAt(ducked.left, kSampleRate, 1'000.0, echoBegin, echoEnd),
              test::magnitudeAt(plain.left, kSampleRate, 1'000.0, echoBegin, echoEnd) * 0.25);
}

TEST(DelayProcessorTest, DoesNotDivergeWithFullFeedback) {
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    auto effect = test::makeRuntime(delayType(), kSampleRate, kMaximumBlockSize,
                                    transparentLoop({{"mix", 100.0}, {"feedback", 95.0}}));

    const auto output = test::render(*effect, test::sine(4 * kLength, kSampleRate, 200.0, 1.0), 256,
                                     {}, 0, &transport);

    EXPECT_TRUE(output.isFinite());
    EXPECT_LT(output.peak(), 4.5f);
    EXPECT_GT(output.peak(), 1.0f);
}

TEST(DelayProcessorTest, CrossfadesADiscreteSwitch) {
    constexpr std::size_t kChangeSample = 16'384;
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    const auto residual = [&](const char* id, const double value) {
        const auto initial = valuesWith({{"mix", 100.0}, {"feedback", 0.0}});
        auto changed = initial;
        changed[test::parameterIndex(delayType(), id)] = value;
        auto effect = test::makeRuntime(delayType(), kSampleRate, kMaximumBlockSize, initial);
        const auto input = test::sine(kLength, kSampleRate, 1'000.0, 0.5);
        auto output = StereoBuffer(kLength);
        constexpr std::size_t kChunk = 256;
        for (std::size_t offset = 0; offset < kLength; offset += kChunk) {
            if (offset == kChangeSample) effect->applyPreviewValues(changed);
            const auto count = std::min(kChunk, kLength - offset);
            const auto slice = take(input, offset, count);
            const auto rendered = test::render(*effect, slice, static_cast<int>(count), {},
                                               static_cast<std::int64_t>(offset), &transport);
            place(rendered, output, offset);
        }
        // Only the switch window is measured: the incoming tap of a longer
        // division starts from the beginning of the buffer, and that onset is
        // not part of the switch.
        return test::decibels(test::residualPeakAbove(output.left, kSampleRate, 4'000.0,
                                                      kChangeSample, kChangeSample + 4'096));
    };

    EXPECT_LT(residual("note_division", 4.0), -40.0);
    EXPECT_LT(residual("routing", 1.0), -40.0);
}

TEST(DelayProcessorTest, KeepsTheEchoAliveUntilItDecaysOut) {
    const auto timebase = tempoMap(120.0);
    const auto transport = test::timelineTransport(timebase, kSampleRate, 0, true);
    auto effect = test::makeRuntime(delayType(), kSampleRate, kMaximumBlockSize,
                                    transparentLoop({{"mix", 100.0}, {"feedback", 0.0}}));

    // The tap reaches four seconds back, so the impulse is still on its way when
    // the first buffer ends and the line keeps it alive.
    const auto beforeEcho = test::render(*effect, test::unitImpulse(4'096), 256, {}, 0, &transport);
    EXPECT_EQ(beforeEcho.peak(), 0.0f);
    EXPECT_TRUE(effect->hasPendingActivity());

    const auto tail =
        test::render(*effect, test::silence(4 * 48'000 + 8'192), 512, {}, 4'096, &transport);
    EXPECT_GT(tail.peak(), 0.1f);
    EXPECT_FALSE(effect->hasPendingActivity());
}

}  // namespace
}  // namespace riffra::effects
