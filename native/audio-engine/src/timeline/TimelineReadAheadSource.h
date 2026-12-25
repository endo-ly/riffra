#pragma once

#include <JuceHeader.h>

#include <algorithm>
#include <atomic>
#include <bit>
#include <cstdint>
#include <memory>
#include <utility>

namespace riffra {

class TimelineReadAheadSource final : public juce::PositionableAudioSource,
                                      private juce::TimeSliceClient {
    static_assert(std::atomic<std::uint64_t>::is_always_lock_free);

public:
    TimelineReadAheadSource(std::unique_ptr<juce::AudioFormatReader> input,
                            juce::TimeSliceThread& worker, int capacity)
        : reader(std::move(input)),
          thread(worker),
          capacity(((capacity + kChunkSamples - 1) / kChunkSamples) * kChunkSamples),
          samples(std::make_unique<std::atomic<std::uint64_t>[]>(this->capacity)),
          tags(std::make_unique<std::atomic<juce::int64>[]>(this->capacity / kChunkSamples)),
          staging(2, kChunkSamples) {
        for (int index = 0; index < this->capacity / kChunkSamples; ++index) tags[index].store(-1);
    }

    ~TimelineReadAheadSource() override { thread.removeTimeSliceClient(this); }

    /// Fills the buffer from the current read position without the worker thread.
    ///
    /// Must run before `prepareToPlay` registers the source with the worker, so
    /// the graph is ready to play the first block without waiting for read-ahead.
    bool primeInitial(int minSamples) {
        const auto position = getNextReadPosition();
        if (position >= reader->lengthInSamples) return true;
        bufferStart = (position / kChunkSamples) * kChunkSamples;
        bufferEnd = bufferStart;
        const auto target = std::min<juce::int64>(reader->lengthInSamples,
                                                  position + std::max<juce::int64>(0, minSamples));
        while (bufferEnd < target) {
            if (capacity - (bufferEnd - bufferStart) < staging.getNumSamples()) return true;
            const auto readStart = bufferEnd;
            if (!readNextChunk()) return false;
            if (bufferEnd == readStart) return true;
        }
        return true;
    }

    void prepareToPlay(int, double) override {
        thread.addTimeSliceClient(this);
        thread.moveToFrontOfQueue(this);
    }
    void releaseResources() override { thread.removeTimeSliceClient(this); }
    void setNextReadPosition(juce::int64 position) override {
        nextPosition.store(position, std::memory_order_release);
    }
    juce::int64 getNextReadPosition() const override {
        return nextPosition.load(std::memory_order_acquire);
    }
    juce::int64 getTotalLength() const override { return reader->lengthInSamples; }
    bool isLooping() const override { return false; }
    bool failed() const noexcept { return readFailed.load(std::memory_order_acquire); }

    void getNextAudioBlock(const juce::AudioSourceChannelInfo& info) override {
        const auto position = getNextReadPosition();
        const auto available = static_cast<int>(std::min<juce::int64>(
            info.numSamples, std::max<juce::int64>(0, reader->lengthInSamples - position)));
        const auto hasRightChannel = info.buffer->getNumChannels() > 1;
        for (int offset = 0; offset < available;) {
            const auto frame = position + offset;
            const auto chunk = frame / kChunkSamples;
            const auto chunkOffset = static_cast<int>(frame % kChunkSamples);
            const auto count = std::min(available - offset, kChunkSamples - chunkOffset);
            const auto slot = static_cast<int>(chunk % (capacity / kChunkSamples));
            if (tags[slot].load(std::memory_order_acquire) != chunk) {
                info.buffer->clear(info.startSample + offset, count);
            } else {
                auto* const left = info.buffer->getWritePointer(0, info.startSample + offset);
                auto* const right = hasRightChannel
                                        ? info.buffer->getWritePointer(1, info.startSample + offset)
                                        : nullptr;
                const auto* const packed = samples.get() + slot * kChunkSamples + chunkOffset;
                for (int i = 0; i < count; ++i) {
                    const auto value = packed[i].load(std::memory_order_relaxed);
                    left[i] = std::bit_cast<float>(static_cast<std::uint32_t>(value));
                    if (right != nullptr)
                        right[i] = std::bit_cast<float>(static_cast<std::uint32_t>(value >> 32));
                }
                std::atomic_thread_fence(std::memory_order_acquire);
                if (tags[slot].load(std::memory_order_relaxed) != chunk)
                    info.buffer->clear(info.startSample + offset, count);
            }
            offset += count;
        }
        if (available < info.numSamples)
            info.buffer->clear(info.startSample + available, info.numSamples - available);
        nextPosition.store(position + info.numSamples, std::memory_order_release);
    }

private:
    static constexpr int kChunkSamples = 2048;

    int useTimeSlice() override {
        const auto position = getNextReadPosition();
        if (position >= reader->lengthInSamples) return 100;
        if (position < bufferStart || position >= bufferEnd) {
            bufferStart = (position / kChunkSamples) * kChunkSamples;
            bufferEnd = bufferStart;
        } else {
            bufferStart = position;
        }
        if (bufferEnd >= reader->lengthInSamples) return 100;
        if (!hasSpareChunk()) {
            const auto delay =
                static_cast<int>(500.0 * (bufferEnd - position) / reader->sampleRate);
            return std::clamp(delay, 1, 100);
        }
        if (!readNextChunk()) return 100;
        return hasSpareChunk() ? 0 : 1;
    }

    /// Whether another chunk fits into the buffered range.
    [[nodiscard]] bool hasSpareChunk() const noexcept {
        return capacity - (bufferEnd - bufferStart) >= staging.getNumSamples();
    }

    /// Reads the chunk after the buffered range into the ring.
    bool readNextChunk() {
        const auto readStart = bufferEnd;
        const auto count = static_cast<int>(std::min<juce::int64>(
            std::min<juce::int64>(reader->lengthInSamples - readStart, staging.getNumSamples()),
            capacity - (bufferEnd - bufferStart)));
        if (count <= 0) return true;
        // Some decoders succeed without filling the frames past the end of their stream.
        staging.clear();
        if (!reader->read(&staging, 0, count, readStart, true, true)) {
            readFailed.store(true, std::memory_order_release);
            return false;
        }
        const auto current = getNextReadPosition();
        if (current < bufferStart || current > readStart + count) return true;
        const auto chunk = readStart / kChunkSamples;
        const auto slot = static_cast<int>(chunk % (capacity / kChunkSamples));
        tags[slot].store(-1, std::memory_order_release);
        // Keep the invalidation visible before the sample rewrites.
        std::atomic_thread_fence(std::memory_order_release);
        for (int i = 0; i < count; ++i) {
            const auto left = std::bit_cast<std::uint32_t>(staging.getSample(0, i));
            const auto right = std::bit_cast<std::uint32_t>(staging.getSample(1, i));
            samples[slot * kChunkSamples + i].store(
                (static_cast<std::uint64_t>(right) << 32) | left, std::memory_order_relaxed);
        }
        tags[slot].store(chunk, std::memory_order_release);
        bufferEnd = readStart + count;
        return true;
    }

    std::unique_ptr<juce::AudioFormatReader> reader;
    juce::TimeSliceThread& thread;
    int capacity;
    std::unique_ptr<std::atomic<std::uint64_t>[]> samples;
    std::unique_ptr<std::atomic<juce::int64>[]> tags;
    juce::AudioBuffer<float> staging;
    std::atomic<juce::int64> nextPosition{0};
    std::atomic<bool> readFailed{false};
    /// Buffered range. Belongs to `primeInitial` until the source joins the worker, then to the
    /// worker alone.
    juce::int64 bufferStart = 0, bufferEnd = 0;
};

}  // namespace riffra
