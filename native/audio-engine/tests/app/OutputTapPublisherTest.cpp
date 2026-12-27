#include <gtest/gtest.h>

#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <thread>
#include <vector>

#include "app/OutputTapPublisher.h"
#include "device/OutputTap.h"
#include "timeline/RealtimeFrame.h"

namespace riffra {
namespace {

RealtimeFrame frameWithTransport(const TransportState state) {
    RealtimeFrame frame;
    frame.transportState = state;
    return frame;
}

void feedStereo(OutputTap& tap, const float value, const int frames, const AudioClock clock) {
    std::vector<float> left(static_cast<std::size_t>(frames), value);
    std::vector<float> right(static_cast<std::size_t>(frames), -value);
    float* output[] = {left.data(), right.data()};
    tap.process(output, 2, frames, clock);
}

class BlockCollector final {
public:
    void push(const OutputBlockSpec& block) {
        const std::lock_guard lock(mutex);
        blocks.push_back(block);
        changed.notify_all();
    }

    [[nodiscard]] bool waitForSize(const std::size_t size,
                                   const std::chrono::milliseconds timeout) {
        std::unique_lock lock(mutex);
        return changed.wait_for(lock, timeout, [&] { return blocks.size() >= size; });
    }

    [[nodiscard]] std::vector<OutputBlockSpec> snapshot() const {
        const std::lock_guard lock(mutex);
        return blocks;
    }

private:
    mutable std::mutex mutex;
    std::condition_variable changed;
    std::vector<OutputBlockSpec> blocks;
};

constexpr int kBlockFrames = 960;

void openAfterDiscarding(OutputTap& tap, OutputTapPublisher& publisher, const bool silenceDevice,
                         const std::uint64_t listenerGeneration) {
    feedStereo(tap, 0.0f, kBlockFrames, AudioClock{1, kBlockFrames});
    publisher.open(silenceDevice, listenerGeneration);
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
    while (tap.available() > 0 && std::chrono::steady_clock::now() < deadline) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    ASSERT_EQ(tap.available(), 0);
}

}  // namespace

TEST(OutputTapPublisherTest, OpensAndClosesTheTapAndPublishesAPreparedBlock) {
    // Arrange
    OutputTap tap;
    tap.prepare(48'000.0);
    BlockCollector collector;
    OutputTapPublisher publisher(
        tap, [] { return frameWithTransport(TransportState::stopped); },
        [&](const OutputBlockSpec& block) { collector.push(block); }, {});

    // Act: opening silences the device and starts publishing; closing restores it.
    publisher.open(true, 3);
    EXPECT_TRUE(tap.deviceSilenced());
    publisher.close();
    EXPECT_FALSE(tap.deviceSilenced());
    publisher.close();

    // Act: reopening with an audible block publishes the block.
    openAfterDiscarding(tap, publisher, false, 4);
    feedStereo(tap, 0.25f, kBlockFrames, AudioClock{1, kBlockFrames});

    // Assert
    ASSERT_TRUE(collector.waitForSize(1, std::chrono::seconds(2)));
    const auto blocks = collector.snapshot();
    ASSERT_EQ(blocks.size(), 1u);
    EXPECT_EQ(blocks[0].sampleRate, 48'000u);
    EXPECT_EQ(blocks[0].clockGeneration, 1u);
    EXPECT_EQ(blocks[0].audioClockSample, static_cast<std::uint64_t>(kBlockFrames));
    EXPECT_EQ(blocks[0].listenerGeneration, 4u);
    EXPECT_FALSE(blocks[0].samples.isEmpty());
    publisher.close();
}

TEST(OutputTapPublisherTest, StampsTheCurrentListenerGenerationOnEveryBlock) {
    // Arrange
    OutputTap tap;
    tap.prepare(48'000.0);
    BlockCollector collector;
    OutputTapPublisher publisher(
        tap, [] { return frameWithTransport(TransportState::playing); },
        [&](const OutputBlockSpec& block) { collector.push(block); }, {});
    openAfterDiscarding(tap, publisher, false, 7);

    // Act: publish with the first listener generation.
    feedStereo(tap, 0.25f, kBlockFrames, AudioClock{5, kBlockFrames});
    ASSERT_TRUE(collector.waitForSize(1, std::chrono::seconds(2)));

    // Act: replace the listener generation while the publisher is running.
    publisher.open(false, 8);
    feedStereo(tap, 0.25f, kBlockFrames, AudioClock{5, 2 * kBlockFrames});
    ASSERT_TRUE(collector.waitForSize(2, std::chrono::seconds(2)));

    // Assert
    const auto blocks = collector.snapshot();
    ASSERT_EQ(blocks.size(), 2u);
    EXPECT_EQ(blocks[0].listenerGeneration, 7u);
    EXPECT_EQ(blocks[1].listenerGeneration, 8u);
    EXPECT_EQ(blocks[0].clockGeneration, 5u);
    EXPECT_EQ(blocks[1].audioClockSample, static_cast<std::uint64_t>(2 * kBlockFrames));

    juce::MemoryOutputStream decoded;
    ASSERT_TRUE(juce::Base64::convertFromBase64(decoded, blocks[0].samples));
    ASSERT_EQ(decoded.getDataSize(), static_cast<std::size_t>(kBlockFrames) * 4u);
    const auto* bytes = static_cast<const std::uint8_t*>(decoded.getData());
    const auto sample16 = [](const std::uint8_t* bytes) {
        return static_cast<std::int16_t>(
            static_cast<std::uint16_t>(bytes[0]) |
            static_cast<std::uint16_t>(static_cast<std::uint16_t>(bytes[1]) << 8u));
    };
    EXPECT_EQ(sample16(bytes), 8192);
    EXPECT_EQ(sample16(bytes + 2), -8192);
    publisher.close();
}

TEST(OutputTapPublisherTest, SuppressesIdleSilenceUntilSoundOrTransportResumes) {
    // Arrange
    OutputTap tap;
    tap.prepare(48'000.0);
    BlockCollector collector;
    OutputTapPublisher::Timing timing;
    timing.pollInterval = std::chrono::milliseconds(2);
    timing.idleSilenceLimit = std::chrono::milliseconds(200);
    std::atomic<TransportState> transport{TransportState::stopped};
    OutputTapPublisher publisher(
        tap, [&] { return frameWithTransport(transport.load()); },
        [&](const OutputBlockSpec& block) { collector.push(block); }, timing);
    openAfterDiscarding(tap, publisher, false, 1);

    // Act: an immediate silent block is still published, then silence is suppressed.
    feedStereo(tap, 0.0f, kBlockFrames, AudioClock{1, 2 * kBlockFrames});
    ASSERT_TRUE(collector.waitForSize(1, std::chrono::seconds(2)));
    std::this_thread::sleep_for(std::chrono::milliseconds(250));
    feedStereo(tap, 0.0f, kBlockFrames, AudioClock{1, 3 * kBlockFrames});
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
    while (tap.available() > 0 && std::chrono::steady_clock::now() < deadline) {
        std::this_thread::sleep_for(std::chrono::milliseconds(2));
    }
    EXPECT_EQ(tap.available(), 0);
    EXPECT_EQ(collector.snapshot().size(), 1u);

    // Act: the transport becoming active publishes silent blocks again.
    transport.store(TransportState::playing);
    feedStereo(tap, 0.0f, kBlockFrames, AudioClock{1, 4 * kBlockFrames});
    ASSERT_TRUE(collector.waitForSize(2, std::chrono::seconds(2)));

    // Act: audible sound publishes again even though the transport is stopped.
    transport.store(TransportState::stopped);
    feedStereo(tap, 0.25f, kBlockFrames, AudioClock{1, 5 * kBlockFrames});
    ASSERT_TRUE(collector.waitForSize(3, std::chrono::seconds(2)));

    // Assert
    const auto blocks = collector.snapshot();
    ASSERT_EQ(blocks.size(), 3u);
    EXPECT_EQ(blocks[1].audioClockSample, static_cast<std::uint64_t>(4 * kBlockFrames));
    EXPECT_EQ(blocks[2].audioClockSample, static_cast<std::uint64_t>(5 * kBlockFrames));
    publisher.close();
}

}  // namespace riffra
