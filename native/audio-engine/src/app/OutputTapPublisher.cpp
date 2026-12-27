#include "OutputTapPublisher.h"

#include <JuceHeader.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <utility>
#include <vector>

#include "contract/SidecarMessages.h"
#include "device/OutputTap.h"
#include "protocol/AudioProtocol.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

/// Converts one stereo block and returns whether any converted sample is audible.
bool encodeBlock(const std::vector<float>& interleavedStereo, const int frames,
                 std::vector<std::uint8_t>& bytes) {
    bytes.clear();
    bool audible = false;
    for (int frame = 0; frame < frames; ++frame) {
        for (int channel = 0; channel < 2; ++channel) {
            const auto raw = interleavedStereo[static_cast<std::size_t>(frame) * 2 +
                                               static_cast<std::size_t>(channel)];
            const auto clamped = std::clamp(raw, -1.0f, 1.0f);
            const auto value = static_cast<std::int16_t>(std::lrintf(clamped * 32767.0f));
            if (value != 0) audible = true;
            const auto bits = static_cast<std::uint16_t>(value);
            bytes.push_back(static_cast<std::uint8_t>(bits & 0xffu));
            bytes.push_back(static_cast<std::uint8_t>((bits >> 8u) & 0xffu));
        }
    }
    return audible;
}

}  // namespace

OutputTapPublisher::OutputTapPublisher(OutputTap& tapIn, TimelineEngine& timelineIn,
                                       ProtocolOutput& protocolOutputIn)
    : OutputTapPublisher(
          tapIn, [timeline = &timelineIn] { return timeline->frame(); },
          [output = &protocolOutputIn](const OutputBlockSpec& block) {
              output->writeEvent(block);
          }) {}

OutputTapPublisher::OutputTapPublisher(OutputTap& tapIn, FrameSource frameSourceIn,
                                       BlockSink blockSinkIn, const Timing timingIn)
    : tap(tapIn),
      frameSource(std::move(frameSourceIn)),
      blockSink(std::move(blockSinkIn)),
      timing(timingIn) {}

OutputTapPublisher::~OutputTapPublisher() { close(); }

void OutputTapPublisher::open(const bool silenceDevice, const std::uint64_t listenerGenerationIn) {
    tap.open(silenceDevice);
    listenerGeneration.store(listenerGenerationIn, std::memory_order_release);
    const std::lock_guard lock(mutex);
    if (reader.joinable()) return;
    stopRequested = false;
    reader = std::thread([this] { run(); });
}

void OutputTapPublisher::close() {
    tap.close();
    {
        const std::lock_guard lock(mutex);
        if (!reader.joinable()) return;
        stopRequested = true;
    }
    wake.notify_all();
    reader.join();
}

void OutputTapPublisher::run() {
    tap.discard();
    std::vector<float> interleavedStereo;
    std::vector<std::uint8_t> bytes;
    auto lastAudibleOrActive = std::chrono::steady_clock::now();

    for (;;) {
        {
            std::unique_lock lock(mutex);
            if (wake.wait_for(lock, timing.pollInterval, [this] { return stopRequested; })) break;
        }

        const auto frame = frameSource();
        const auto active = frame.transportState == TransportState::playing ||
                            frame.transportState == TransportState::starting ||
                            frame.recordingPhase != RecordingPhase::idle;
        const auto now = std::chrono::steady_clock::now();
        if (active) lastAudibleOrActive = now;

        const auto rate = tap.sampleRate();
        if (!(rate > 0.0)) continue;
        const auto targetFrames =
            std::max(1, static_cast<int>(std::lround(rate * timing.blockSeconds)));
        interleavedStereo.resize(static_cast<std::size_t>(targetFrames) * 2);
        while (tap.available() >= targetFrames) {
            const auto endClock = tap.read(interleavedStereo.data(), targetFrames);
            if (tap.sampleRate() != rate) break;

            if (encodeBlock(interleavedStereo, targetFrames, bytes)) lastAudibleOrActive = now;
            if (now - lastAudibleOrActive > timing.idleSilenceLimit) continue;

            OutputBlockSpec block;
            block.sampleRate = static_cast<std::uint32_t>(std::lround(rate));
            block.clockGeneration = endClock.generation;
            block.audioClockSample = endClock.sample;
            block.listenerGeneration = listenerGeneration.load(std::memory_order_acquire);
            block.samples = juce::Base64::toBase64(bytes.data(), bytes.size());
            blockSink(block);
        }
    }
}

}  // namespace riffra
