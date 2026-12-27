#include "OutputTap.h"

#include <algorithm>

namespace riffra {

OutputTap::OutputTap() : ring(kFrameCapacity * 2) { publishMetadata(); }

void OutputTap::open(const bool silenceDevice) noexcept {
    silenceRequested.store(silenceDevice, std::memory_order_release);
}

void OutputTap::close() noexcept { silenceRequested.store(false, std::memory_order_release); }

bool OutputTap::deviceSilenced() const noexcept {
    return silenceRequested.load(std::memory_order_acquire);
}

void OutputTap::prepare(const double sampleRate) noexcept {
    sampleRateValue = sampleRate;
    rampStep =
        sampleRate > 0.0 ? static_cast<float>(1.0 / (sampleRate * kSilenceReleaseSeconds)) : 1.0f;
    continuityStart = writtenFrames;
    gapPending = false;
    publishMetadata();
}

void OutputTap::process(float* const* output, const int channels, const int samples,
                        const AudioClock clock) noexcept {
    if (samples > 0) {
        if (static_cast<std::size_t>(samples) <= static_cast<std::size_t>(fifo.getFreeSpace())) {
            if (gapPending) continuityStart = writtenFrames;
            int startIndex1 = 0;
            int blockSize1 = 0;
            int startIndex2 = 0;
            int blockSize2 = 0;
            fifo.prepareToWrite(samples, startIndex1, blockSize1, startIndex2, blockSize2);
            writeStereoFrames(startIndex1, blockSize1, 0, output, channels);
            writeStereoFrames(startIndex2, blockSize2, blockSize1, output, channels);
            fifo.finishedWrite(blockSize1 + blockSize2);
            writtenFrames += static_cast<std::uint64_t>(blockSize1 + blockSize2);
            lastClock = clock;
            gapPending = false;
            publishMetadata();
        } else {
            gapPending = true;
        }
    }
    applyDeviceSilence(output, channels, samples);
}

int OutputTap::available() const noexcept {
    const auto metadata = published.read();
    const auto start = std::max(consumedFrames, metadata.continuityStart);
    return metadata.writtenFrames > start ? static_cast<int>(metadata.writtenFrames - start) : 0;
}

AudioClock OutputTap::read(float* interleavedStereo, const int frames) noexcept {
    const auto metadata = published.read();
    if (consumedFrames < metadata.continuityStart)
        discardFrames(metadata.continuityStart - consumedFrames);
    const auto availableFrames =
        metadata.writtenFrames > consumedFrames ? metadata.writtenFrames - consumedFrames : 0;
    const auto count = static_cast<int>(std::min<std::uint64_t>(
        frames > 0 ? static_cast<std::uint64_t>(frames) : 0, availableFrames));
    if (count > 0) {
        int startIndex1 = 0;
        int blockSize1 = 0;
        int startIndex2 = 0;
        int blockSize2 = 0;
        fifo.prepareToRead(count, startIndex1, blockSize1, startIndex2, blockSize2);
        copyInterleaved(startIndex1, blockSize1, 0, interleavedStereo);
        copyInterleaved(startIndex2, blockSize2, blockSize1, interleavedStereo);
        fifo.finishedRead(blockSize1 + blockSize2);
        consumedFrames += static_cast<std::uint64_t>(blockSize1 + blockSize2);
    }
    auto endClock = metadata.clock;
    endClock.sample -= availableFrames - static_cast<std::uint64_t>(count);
    return endClock;
}

void OutputTap::discard() noexcept {
    const auto ready = static_cast<std::uint64_t>(fifo.getNumReady());
    if (ready > 0) discardFrames(ready);
}

double OutputTap::sampleRate() const noexcept { return published.read().sampleRate; }

void OutputTap::publishMetadata() noexcept {
    published.write(Published{writtenFrames, continuityStart, lastClock, sampleRateValue});
}

void OutputTap::discardFrames(const std::uint64_t frames) noexcept {
    int startIndex1 = 0;
    int blockSize1 = 0;
    int startIndex2 = 0;
    int blockSize2 = 0;
    fifo.prepareToRead(static_cast<int>(std::min<std::uint64_t>(
                           frames, static_cast<std::uint64_t>(fifo.getNumReady()))),
                       startIndex1, blockSize1, startIndex2, blockSize2);
    const auto consumed = static_cast<std::uint64_t>(blockSize1 + blockSize2);
    fifo.finishedRead(static_cast<int>(consumed));
    consumedFrames += consumed;
}

void OutputTap::writeStereoFrames(const int destinationStart, const int count,
                                  const int sourceOffset, float* const* output,
                                  const int channels) noexcept {
    if (count <= 0) return;
    const auto* left = channels > 0 ? output[0] : nullptr;
    const auto* right = channels > 1 ? output[1] : nullptr;
    for (int frame = 0; frame < count; ++frame) {
        const auto source = sourceOffset + frame;
        const auto leftValue = left != nullptr ? left[source] : 0.0f;
        const auto rightValue =
            channels == 1 ? leftValue : (right != nullptr ? right[source] : 0.0f);
        const auto destination = static_cast<std::size_t>(destinationStart + frame) * 2;
        ring[destination] = leftValue;
        ring[destination + 1] = rightValue;
    }
}

void OutputTap::copyInterleaved(const int sourceStart, const int count, const int outputFrameOffset,
                                float* interleavedStereo) const noexcept {
    for (int frame = 0; frame < count; ++frame) {
        const auto source = static_cast<std::size_t>(sourceStart + frame) * 2;
        const auto destination = static_cast<std::size_t>(outputFrameOffset + frame) * 2;
        interleavedStereo[destination] = ring[source];
        interleavedStereo[destination + 1] = ring[source + 1];
    }
}

void OutputTap::applyDeviceSilence(float* const* output, const int channels,
                                   const int samples) noexcept {
    if (samples <= 0) return;
    if (silenceRequested.load(std::memory_order_acquire)) {
        deviceGain = 0.0f;
        for (int channel = 0; channel < channels; ++channel)
            if (output[channel] != nullptr)
                juce::FloatVectorOperations::clear(output[channel], samples);
        return;
    }
    if (deviceGain >= 1.0f) return;
    for (int sample = 0; sample < samples; ++sample) {
        deviceGain = std::min(1.0f, deviceGain + rampStep);
        for (int channel = 0; channel < channels; ++channel)
            if (output[channel] != nullptr) output[channel][sample] *= deviceGain;
    }
}

}  // namespace riffra
