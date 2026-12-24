#include <gtest/gtest.h>

#include <cmath>

#include "pipeline/FeedbackDetector.h"

namespace riffra {
namespace {

constexpr double kSampleRate = 48000.0;
constexpr int kBlockSize = 256;

}  // namespace

TEST(FeedbackDetectorTest, DetectsSustainedNearPeakInput) {
    FeedbackDetector detector;
    detector.prepare(kSampleRate);

    const auto sustainedBlocks =
        static_cast<int>(std::ceil(kSampleRate * 300.0 / 1000.0 / kBlockSize));
    for (int block = 0; block < sustainedBlocks; ++block) detector.observe(0.99f, kBlockSize, true);

    EXPECT_TRUE(detector.isSuspected());
}

TEST(FeedbackDetectorTest, IgnoresBriefPeak) {
    FeedbackDetector detector;
    detector.prepare(kSampleRate);

    const auto briefBlocks = static_cast<int>(std::ceil(kSampleRate * 50.0 / 1000.0 / kBlockSize));
    for (int block = 0; block < briefBlocks; ++block) detector.observe(0.99f, kBlockSize, true);
    detector.observe(0.1f, kBlockSize, true);

    EXPECT_FALSE(detector.isSuspected());
}

}  // namespace riffra
