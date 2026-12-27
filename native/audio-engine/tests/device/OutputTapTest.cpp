#include <gtest/gtest.h>

#include <array>
#include <vector>

#include "device/OutputTap.h"

namespace riffra {

TEST(OutputTapTest, CopiesFinalOutputAndReportsTheClockAtTheEndOfFramesRead) {
    // Arrange
    OutputTap tap;
    tap.prepare(48'000.0);
    tap.open(false);
    std::array<float, 100> left{};
    std::array<float, 100> right{};
    for (std::size_t index = 0; index < left.size(); ++index) {
        left[index] = static_cast<float>(index) / 100.0f;
        right[index] = -1.0f + static_cast<float>(index) / 100.0f;
    }
    float* output[] = {left.data(), right.data()};
    tap.process(output, 2, 100, AudioClock{5, 1'000});
    tap.process(output, 2, 100, AudioClock{5, 1'100});

    // Act
    std::array<float, 300> firstRead{};
    std::array<float, 100> secondRead{};
    const auto firstClock = tap.read(firstRead.data(), 150);
    const auto secondClock = tap.read(secondRead.data(), 50);

    // Assert
    EXPECT_EQ(firstClock.generation, 5u);
    EXPECT_EQ(firstClock.sample, 1'050u);
    EXPECT_EQ(secondClock.generation, 5u);
    EXPECT_EQ(secondClock.sample, 1'100u);
    EXPECT_EQ(tap.available(), 0);
    for (std::size_t index = 0; index < left.size(); ++index) {
        EXPECT_FLOAT_EQ(firstRead[index * 2], left[index]);
        EXPECT_FLOAT_EQ(firstRead[index * 2 + 1], right[index]);
    }
    for (std::size_t index = 0; index < 50; ++index) {
        EXPECT_FLOAT_EQ(firstRead[(100 + index) * 2], left[index]);
        EXPECT_FLOAT_EQ(firstRead[(100 + index) * 2 + 1], right[index]);
        EXPECT_FLOAT_EQ(secondRead[index * 2], left[50 + index]);
        EXPECT_FLOAT_EQ(secondRead[index * 2 + 1], right[50 + index]);
    }
}

TEST(OutputTapTest, KeepsCopiedSoundWhileSilencingAndRestoresOverFiftyMilliseconds) {
    // Arrange
    constexpr int releaseFrames = 2'400;
    OutputTap tap;
    tap.prepare(48'000.0);
    tap.open(true);
    std::array<float, releaseFrames> left{};
    std::array<float, releaseFrames> right{};
    left.fill(0.5f);
    right.fill(-0.5f);
    float* output[] = {left.data(), right.data()};

    // Act: silence the device after copying the final output.
    tap.process(output, 2, releaseFrames, AudioClock{1, releaseFrames});
    std::vector<float> copied(static_cast<std::size_t>(releaseFrames) * 2);
    const auto endClock = tap.read(copied.data(), releaseFrames);

    // Assert: the device is silent, but the listener receives the original block.
    ASSERT_TRUE(tap.deviceSilenced());
    for (int index = 0; index < releaseFrames; ++index) {
        ASSERT_FLOAT_EQ(output[0][index], 0.0f);
        ASSERT_FLOAT_EQ(output[1][index], 0.0f);
    }
    ASSERT_EQ(endClock.generation, 1u);
    ASSERT_EQ(endClock.sample, static_cast<std::uint64_t>(releaseFrames));
    for (int index = 0; index < releaseFrames; ++index) {
        ASSERT_FLOAT_EQ(copied[static_cast<std::size_t>(index) * 2], 0.5f);
        ASSERT_FLOAT_EQ(copied[static_cast<std::size_t>(index) * 2 + 1], -0.5f);
    }

    // Act: release the mute; the gain ramps back over 50 ms.
    tap.close();
    EXPECT_FALSE(tap.deviceSilenced());
    std::array<float, releaseFrames> firstHalf{};
    std::array<float, releaseFrames> secondHalf{};
    firstHalf.fill(0.5f);
    secondHalf.fill(0.5f);
    float* firstOutput[] = {firstHalf.data()};
    float* secondOutput[] = {secondHalf.data()};
    tap.process(firstOutput, 1, releaseFrames / 2, AudioClock{1, 1});
    tap.process(secondOutput, 1, releaseFrames / 2, AudioClock{1, 2});

    // Assert
    EXPECT_NEAR(firstHalf.front(), 0.5f / releaseFrames, 1.0e-6f);
    EXPECT_NEAR(firstHalf[releaseFrames / 2 - 1], 0.5f * 0.5f, 1.0e-5f);
    EXPECT_NEAR(secondHalf[releaseFrames / 2 - 1], 0.5f, 1.0e-5f);
}

TEST(OutputTapTest, DropsWholeBlockWhenSpaceIsInsufficientAndRecovers) {
    // Arrange
    constexpr int blockFrames = 1'024;
    constexpr int storedBlocks = 63;
    OutputTap tap;
    tap.prepare(48'000.0);
    tap.open(false);
    std::array<float, blockFrames> left{};
    std::array<float, blockFrames> right{};
    float* output[] = {left.data(), right.data()};
    for (int block = 0; block < storedBlocks; ++block) {
        left.fill(static_cast<float>(block + 1));
        right.fill(static_cast<float>(block + 1));
        tap.process(output, 2, blockFrames,
                    AudioClock{1, static_cast<std::uint64_t>(block + 1) * blockFrames});
    }
    ASSERT_EQ(tap.available(), storedBlocks * blockFrames);

    // Act: one more block does not fit and is discarded as a whole.
    left.fill(99.0f);
    right.fill(99.0f);
    tap.process(output, 2, blockFrames, AudioClock{1, 999'999});

    // Assert: buffered sound and its clock are unchanged.
    ASSERT_EQ(tap.available(), storedBlocks * blockFrames);
    std::vector<float> copied(static_cast<std::size_t>(storedBlocks * blockFrames) * 2);
    const auto storedClock = tap.read(copied.data(), storedBlocks * blockFrames);
    EXPECT_EQ(storedClock.generation, 1u);
    EXPECT_EQ(storedClock.sample, static_cast<std::uint64_t>(storedBlocks * blockFrames));
    EXPECT_FLOAT_EQ(copied.front(), 1.0f);
    EXPECT_FLOAT_EQ(copied.back(), static_cast<float>(storedBlocks));

    // Act: after draining, the next block is accepted with its own clock.
    left.fill(7.0f);
    right.fill(-7.0f);
    tap.process(output, 2, blockFrames, AudioClock{1, 100'000});
    std::vector<float> recovered(static_cast<std::size_t>(blockFrames) * 2);
    const auto recoveredClock = tap.read(recovered.data(), blockFrames);

    // Assert
    EXPECT_EQ(tap.available(), 0);
    EXPECT_EQ(recoveredClock.generation, 1u);
    EXPECT_EQ(recoveredClock.sample, 100'000u);
    EXPECT_FLOAT_EQ(recovered.front(), 7.0f);
    EXPECT_FLOAT_EQ(recovered.back(), -7.0f);
}

TEST(OutputTapTest, PrepareDropsBufferedSoundFromThePreviousSampleRate) {
    // Arrange
    OutputTap tap;
    tap.prepare(48'000.0);
    tap.open(false);
    std::array<float, 64> left{};
    std::array<float, 64> right{};
    left.fill(1.0f);
    right.fill(1.0f);
    float* output[] = {left.data(), right.data()};
    tap.process(output, 2, 64, AudioClock{1, 64});
    ASSERT_EQ(tap.available(), 64);

    // Act
    tap.prepare(44'100.0);
    EXPECT_EQ(tap.available(), 0);
    std::array<float, 32> newLeft{};
    std::array<float, 32> newRight{};
    newLeft.fill(2.0f);
    newRight.fill(-2.0f);
    float* newOutput[] = {newLeft.data(), newRight.data()};
    tap.process(newOutput, 2, 32, AudioClock{2, 32});
    std::array<float, 64> copied{};
    const auto endClock = tap.read(copied.data(), 32);

    // Assert
    EXPECT_EQ(tap.sampleRate(), 44'100.0);
    EXPECT_EQ(endClock.generation, 2u);
    EXPECT_EQ(endClock.sample, 32u);
    for (std::size_t index = 0; index < 32; ++index) {
        EXPECT_FLOAT_EQ(copied[index * 2], 2.0f);
        EXPECT_FLOAT_EQ(copied[index * 2 + 1], -2.0f);
    }
}

}  // namespace riffra
