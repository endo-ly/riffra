/* ========================================
 *  kWoodRoom - kWoodRoom.cpp
 *  Copyright (c) 2018 Chris Johnson, Airwindows uses the MIT license
 * ======================================== */

#include "RoomReverbProcessor.h"

#include <algorithm>
#include <cmath>
#include <numbers>

namespace riffra::effects {
namespace {

inline constexpr auto kWrapperIndices = reverbWrapperIndices(reverbRoomParameters);
inline constexpr std::size_t kDecay = catalogIndex(reverbRoomParameters, "decay");
inline constexpr std::size_t kDamping = catalogIndex(reverbRoomParameters, "damping");
inline constexpr std::size_t kDistance = catalogIndex(reverbRoomParameters, "distance");
inline constexpr std::size_t kEarlyLevel = catalogIndex(reverbRoomParameters, "early_level");

/// Tail the processor keeps producing signal for, in seconds.
constexpr double kTailSeconds = 2.0;
/// Rate the delay tables are written for, in Hz.
constexpr double kReferenceRateHz = 22050.0;
/// Length of the exchange between two distances, in seconds.
constexpr double kDistanceFadeSeconds = 0.1;
/// Delays the distance selects from, in reference samples.
constexpr std::array<int, 36> kEarlyDelays{
    0,   3,   8,   11,  12,  15,  27,  30,  30,  33,  68,  96,  100, 109, 154, 169, 169, 173,
    188, 238, 243, 291, 296, 339, 372, 411, 465, 499, 573, 574, 581, 598, 655, 685, 831, 832};
/// Offset of each early delay from the first one of its network.
constexpr std::array<int, 9> kEarlyOffsets{3, 7, 8, 2, 4, 6, 0, 1, 5};
/// First early delay of the farthest distance.
constexpr int kFarthestStart = 27;
/// Late delays, in reference samples.
constexpr std::array<int, 36> kLateDelays{
    154, 832, 109, 685, 33,  12,  27, 30, 339, 499, 296, 169, 169, 831, 15,  411, 238, 68,
    0,   8,   655, 581, 465, 173, 3,  96, 573, 243, 30,  188, 291, 11,  372, 574, 100, 598};
/// Level of the early reflections, inverted against the direct sound.
constexpr double kEarlyScale = -0.0625;
/// Level of the late network, which gains three times per stage.
constexpr double kLateScale = 0.5 / 512.0;
/// Feedback gain of the longest decay.
constexpr double kMaximumFeedback = 0.00130208333333;
/// Curvature of the decay control.
constexpr double kDecayExponent = std::numbers::phi;
/// Damping edge without damping, and the ratio full damping lowers it by.
constexpr double kOpenDampingHz = 20000.0;
constexpr double kFullDampingRatio = 1000.0 / 20000.0;
/// Output level that keeps the default wet power between 200 Hz and 5 kHz equal
/// to the input.
constexpr double kOutputScale = -0.6045;

/// Mixes the lines of one stage with an orthogonal matrix scaled by three.
template <std::size_t Lines>
[[nodiscard]] std::array<double, Lines> mixLines(std::array<double, Lines> lines) noexcept {
    auto sum = 0.0;
    for (const auto line : lines) sum += line;
    for (auto& line : lines) line = line * 3.0 - sum * (6.0 / static_cast<double>(Lines));
    return lines;
}

/// Table position of one delay. The right channel reads the square table of the
/// left one transposed and in reverse stage order.
template <std::size_t Lines>
[[nodiscard]] constexpr std::size_t tableIndex(const std::size_t channel, const std::size_t stage,
                                               const std::size_t line) noexcept {
    return channel == 0 ? Lines * stage + line : Lines * line + (Lines - 1 - stage);
}

}  // namespace

void RoomReverbProcessor::TankDelay::prepare(const std::span<double> storage) noexcept {
    buffer = storage;
    index = 0;
    length = static_cast<int>(storage.size()) - 1;
}

void RoomReverbProcessor::TankDelay::clear() noexcept {
    std::fill(buffer.begin(), buffer.end(), 0.0);
    index = 0;
}

void RoomReverbProcessor::TankDelay::restart(const int samples) noexcept {
    clear();
    length = samples;
}

double RoomReverbProcessor::TankDelay::step(const double input) noexcept {
    buffer[static_cast<std::size_t>(index)] = input;
    index = index == length ? 0 : index + 1;
    return buffer[static_cast<std::size_t>(index)];
}

int RoomReverbProcessor::delaySamples(const int referenceSteps) const noexcept {
    return std::max(1,
                    static_cast<int>(std::lround(referenceSteps * sampleRate / kReferenceRateHz)));
}

void RoomReverbProcessor::prepare(const double value, const int) {
    sampleRate = std::max(1.0, value);
    tail = static_cast<int>(std::ceil(kTailSeconds * sampleRate));
    maximumDelay =
        delaySamples(std::max(std::ranges::max(kEarlyDelays), std::ranges::max(kLateDelays)));
    const auto forEachDelay = [&](auto&& visit) noexcept {
        for (auto& network : early)
            for (std::size_t channel = 0; channel < 2; ++channel)
                for (std::size_t stage = 0; stage < kEarlyLines; ++stage)
                    for (std::size_t line = 0; line < kEarlyLines; ++line) {
                        const auto offset =
                            kEarlyOffsets[tableIndex<kEarlyLines>(channel, stage, line)];
                        const auto longest = delaySamples(
                            kEarlyDelays[static_cast<std::size_t>(kFarthestStart + offset)]);
                        visit(network[channel][stage][line], longest);
                    }
        for (std::size_t channel = 0; channel < 2; ++channel)
            for (std::size_t stage = 0; stage < kLateLines; ++stage)
                for (std::size_t line = 0; line < kLateLines; ++line) {
                    const auto length =
                        delaySamples(kLateDelays[tableIndex<kLateLines>(channel, stage, line)]);
                    visit(late[channel][stage][line], length);
                }
    };
    std::size_t totalSlots = 0;
    forEachDelay([&](TankDelay&, const int delayLength) noexcept {
        totalSlots += static_cast<std::size_t>(delayLength) + 1;
    });
    delayStorage.assign(totalSlots, 0.0);
    std::size_t cursor = 0;
    forEachDelay([&](TankDelay& delay, const int delayLength) noexcept {
        const auto slots = static_cast<std::size_t>(delayLength) + 1;
        delay.prepare(std::span<double>{delayStorage.data() + cursor, slots});
        cursor += slots;
    });
    earlyFade.prepare(sampleRate, kDistanceFadeSeconds);
    wrapper.prepare(sampleRate);
    decay.prepare(sampleRate, ParameterSmoother::Domain::linear);
    damping.prepare(sampleRate, ParameterSmoother::Domain::linear);
    earlyLevel.prepare(sampleRate, ParameterSmoother::Domain::linear);
    setCatalogDefaults(*this, reverbRoomParameters);
    reset();
}

void RoomReverbProcessor::setParameterValues(const std::span<const double> values,
                                             const std::uint32_t immediateMask) noexcept {
    if (values.size() < reverbRoomParameters.size()) return;
    applyParameter(decay, values, kDecay, immediateMask);
    applyParameter(damping, values, kDamping, immediateMask);
    applyParameter(earlyLevel, values, kEarlyLevel, immediateMask);
    targetStart = static_cast<int>(values[kDistance] * 0.01 * kFarthestStart);
    wrapper.setTargets(values, kWrapperIndices, immediateMask);
}

void RoomReverbProcessor::process(const InternalEffectBlock& block) noexcept {
    wrapper.process(
        block, [this](const int samples) { beginTankSegment(samples); },
        [this](const double inputLeft, const double inputRight, double& wetLeft, double& wetRight) {
            processTankSample(inputLeft, inputRight, wetLeft, wetRight);
        });
}

void RoomReverbProcessor::beginTankSegment(const int samples) noexcept {
    decay.advance(samples);
    damping.advance(samples);
    earlyLevel.advance(samples);
    const auto settings = tankSettings();
    feedbackGain.moveTo(settings.feedback, samples);
    dampingShare.moveTo(settings.damping, samples);
    earlyGain.moveTo(settings.early, samples);
    if (targetStart == activeStart || earlyFade.value() < 1.0) return;
    activeEarly = 1 - activeEarly;
    voiceEarly(activeEarly);
    earlyFillSamples =
        static_cast<int>(kEarlyLines) *
        delaySamples(
            kEarlyDelays[static_cast<std::size_t>(activeStart + std::ranges::max(kEarlyOffsets))]);
    earlyFade.snapTo(0.0);
    earlyFade.setGoal(1.0);
}

RoomReverbProcessor::TankSettings RoomReverbProcessor::tankSettings() const noexcept {
    TankSettings settings;
    settings.feedback =
        (1.0 - std::pow(1.0 - decay.value() * 0.01, kDecayExponent)) * kMaximumFeedback;
    if (const auto amount = damping.value() * 0.01; amount > 0.0) {
        const auto hz = kOpenDampingHz * std::pow(kFullDampingRatio, amount);
        settings.damping = 1.0 - std::exp(-2.0 * std::numbers::pi * hz / sampleRate);
    }
    const auto level = earlyLevel.value() * 0.01;
    settings.early = level * level;
    return settings;
}

void RoomReverbProcessor::snapSettings() noexcept {
    const auto settings = tankSettings();
    feedbackGain.snapTo(settings.feedback);
    dampingShare.snapTo(settings.damping);
    earlyGain.snapTo(settings.early);
}

void RoomReverbProcessor::processTankSample(const double inputLeft, const double inputRight,
                                            double& wetLeft, double& wetRight) noexcept {
    const TankSettings settings{feedbackGain.next(), dampingShare.next(), earlyGain.next()};
    activity.beginStep();
    if (earlyFillSamples > 0)
        --earlyFillSamples;
    else
        earlyFade.advance(1);
    const auto fade = earlyFade.value();
    const auto previousFeedback = feedbackLines;
    const std::array<double, 2> inputs{inputLeft, inputRight};
    std::array<double, 2> wet{};
    for (std::size_t channel = 0; channel < 2; ++channel) {
        const auto input = inputs[channel];
        auto reflections = runEarly(activeEarly, channel, input);
        if (fade < 1.0) {
            const auto replaced = runEarly(1 - activeEarly, channel, input);
            reflections = replaced + (reflections - replaced) * fade;
        }
        const auto& returned = previousFeedback[1 - channel];
        std::array<double, kLateLines> lines{};
        for (std::size_t line = 0; line < kLateLines; ++line)
            lines[line] =
                input - reflections + returned[(line + 1) % kLateLines] * settings.feedback;
        const auto mixed = mixLines(runStages(late[channel], lines));
        auto& feedback = feedbackLines[channel];
        for (std::size_t line = 0; line < kLateLines; ++line)
            feedback[line] =
                flushDenormal(feedback[line] + (mixed[line] - feedback[line]) * settings.damping);
        wet[channel] = kOutputScale * (mixed[0] * kLateScale + reflections * settings.early);
    }
    wetLeft = wet[0];
    wetRight = wet[1];
}

template <std::size_t Lines>
std::array<double, Lines> RoomReverbProcessor::runStages(
    std::array<std::array<TankDelay, Lines>, Lines>& stages,
    std::array<double, Lines> lines) noexcept {
    auto stagePeak = 0.0;
    for (std::size_t stage = 0; stage < Lines; ++stage) {
        if (stage > 0) lines = mixLines(lines);
        for (std::size_t line = 0; line < Lines; ++line) {
            stagePeak = std::max(stagePeak, std::abs(lines[line]));
            lines[line] = stages[stage][line].step(lines[line]);
        }
    }
    activity.track(stagePeak);
    return lines;
}

double RoomReverbProcessor::runEarly(const std::size_t network, const std::size_t channel,
                                     const double input) noexcept {
    std::array<double, kEarlyLines> lines{};
    lines.fill(input);
    return mixLines(runStages(early[network][channel], lines))[0] * kEarlyScale;
}

void RoomReverbProcessor::voiceEarly(const std::size_t network) noexcept {
    activeStart = targetStart;
    for (std::size_t channel = 0; channel < 2; ++channel)
        for (std::size_t stage = 0; stage < kEarlyLines; ++stage)
            for (std::size_t line = 0; line < kEarlyLines; ++line) {
                const auto offset = kEarlyOffsets[tableIndex<kEarlyLines>(channel, stage, line)];
                early[network][channel][stage][line].restart(
                    delaySamples(kEarlyDelays[static_cast<std::size_t>(activeStart + offset)]));
            }
}

void RoomReverbProcessor::advanceSilence(const int numSamples) noexcept {
    if (numSamples <= 0) return;
    decay.advance(numSamples);
    damping.advance(numSamples);
    earlyLevel.advance(numSamples);
    snapSettings();
    wrapper.advanceSilence(numSamples);
    clearTank();
}

void RoomReverbProcessor::reset() noexcept {
    decay.snapToTarget();
    damping.snapToTarget();
    earlyLevel.snapToTarget();
    snapSettings();
    wrapper.reset();
    clearTank();
}

void RoomReverbProcessor::clearTank() noexcept {
    voiceEarly(activeEarly);
    earlyFade.snapTo(1.0);
    earlyFillSamples = 0;
    for (auto& channel : late)
        for (auto& stage : channel)
            for (auto& delay : stage) delay.clear();
    feedbackLines = {};
    activity.reset();
}

}  // namespace riffra::effects
