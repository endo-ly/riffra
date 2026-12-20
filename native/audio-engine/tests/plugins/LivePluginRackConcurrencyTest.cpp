#include <gtest/gtest.h>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <optional>
#include <thread>
#include <utility>
#include <vector>

#include "plugins/BuildingPluginRack.h"
#include "plugins/LivePluginRack.h"
#include "plugins/PluginRackHelpers.h"
#include "support/TestAudioProcessor.h"

namespace riffra {
namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kBlockSize = 32;
constexpr std::size_t kProjectionIterations = 600;
constexpr std::size_t kMaximumProjectionIterations = 3'000;
constexpr std::size_t kMinimumWorkerIterations = 96;

std::shared_ptr<LivePluginRack> installRack(std::vector<std::shared_ptr<ProcessorTrace>>& traces,
                                            juce::String& error) {
    auto trace = std::make_shared<ProcessorTrace>();
    trace->opaqueState = 42;
    auto rack = PluginRackTestPeer::install(std::make_unique<TestProcessor>(*trace, true, false),
                                            kSampleRate, kBlockSize, error);
    if (rack != nullptr) traces.push_back(std::move(trace));
    return rack;
}

}  // namespace

TEST(LivePluginRackConcurrencyTest,
     ReusesAndSwapsRacksUnderConcurrentAudioQueryPreviewAndObservation) {
    // Arrange
    juce::String error;
    std::vector<std::shared_ptr<ProcessorTrace>> traces;
    auto initial = installRack(traces, error);
    ASSERT_NE(initial, nullptr) << error;

    std::atomic<std::shared_ptr<LivePluginRack>> current;
    current.store(initial, std::memory_order_release);
    std::atomic<int> ready{0};
    std::atomic<bool> go{false};
    std::atomic<bool> done{false};
    std::atomic<bool> failed{false};
    std::atomic<const char*> failure{nullptr};
    std::atomic<std::size_t> audioProgress{0};
    std::atomic<std::size_t> queryProgress{0};
    std::atomic<std::size_t> previewProgress{0};
    std::atomic<std::size_t> observationProgress{0};
    std::atomic<std::size_t> rebuildCount{0};

    const auto arrive = [&] {
        ready.fetch_add(1, std::memory_order_release);
        while (!go.load(std::memory_order_acquire)) std::this_thread::yield();
    };
    const auto fail = [&](const char* reason) {
        bool expected = false;
        if (failed.compare_exchange_strong(expected, true, std::memory_order_acq_rel))
            failure.store(reason, std::memory_order_release);
        done.store(true, std::memory_order_release);
    };

    std::thread audio([&] {
        arrive();
        std::array<float, kBlockSize> left{}, right{};
        const std::array<float*, 2> outputs{left.data(), right.data()};
        std::size_t iterations = 0;
        while (!failed.load(std::memory_order_acquire) &&
               (!done.load(std::memory_order_acquire) || iterations < kMinimumWorkerIterations)) {
            auto rack = current.load(std::memory_order_acquire);
            if (rack == nullptr) {
                fail("audio thread lost the current rack");
                return;
            }
            for (int block = 0; block < 4; ++block)
                rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);
            ++iterations;
            audioProgress.fetch_add(1, std::memory_order_relaxed);
        }
    });

    std::thread projection([&] {
        arrive();
        std::size_t iteration = 0;
        while (!failed.load(std::memory_order_acquire) &&
               (iteration < kProjectionIterations ||
                audioProgress.load(std::memory_order_relaxed) < kMinimumWorkerIterations ||
                queryProgress.load(std::memory_order_relaxed) < kMinimumWorkerIterations ||
                previewProgress.load(std::memory_order_relaxed) < kMinimumWorkerIterations ||
                observationProgress.load(std::memory_order_relaxed) < kMinimumWorkerIterations)) {
            if (iteration >= kMaximumProjectionIterations) {
                fail("projection stress exceeded its iteration bound");
                return;
            }
            auto rack = current.load(std::memory_order_acquire);
            if (rack == nullptr) {
                fail("projection thread lost the current rack");
                return;
            }
            PluginStateSpec state;
            state.parameterValues = {iteration % 2 == 0 ? 0.25f : 0.75f};
            state.bypassed = iteration % 2 != 0;
            switch (iteration % 3) {
                case 0: {
                    const auto acknowledged = rack->nextEditToken();
                    if (iteration % 2 == 0) (void)rack->nextEditToken();
                    state.acknowledgedEditToken = acknowledged;
                    state.programIndex = rack->persistedProgramIndex();
                    state.stateFilePath = rack->persistedStateFile();
                    if (classifyPluginReuse(*rack, state) != PluginReuseBranch::acknowledged) {
                        fail("acknowledged token did not select the no-op reuse branch");
                        return;
                    }
                    applyPluginReuse(*rack, {PluginReuseBranch::acknowledged, state});
                    break;
                }
                case 1:
                    state.programIndex = rack->persistedProgramIndex();
                    state.stateFilePath = rack->persistedStateFile();
                    if (classifyPluginReuse(*rack, state) != PluginReuseBranch::parameterUpdate) {
                        fail("unchanged state file did not select the parameter reuse branch");
                        return;
                    }
                    applyPluginReuse(*rack, {PluginReuseBranch::parameterUpdate, state});
                    break;
                default: {
                    const auto previousProgram = rack->persistedProgramIndex();
                    state.stateFilePath = rack->persistedStateFile();
                    state.parameterValues.clear();
                    state.programIndex =
                        previousProgram.has_value() && *previousProgram == 0u ? 1u : 0u;
                    if (classifyPluginReuse(*rack, state).has_value()) {
                        fail("changed program index did not select the rebuild branch");
                        return;
                    }
                    auto trace = std::make_shared<ProcessorTrace>();
                    trace->opaqueState = 42;
                    juce::String localError;
                    auto building = PluginRackTestPeer::makeBuilding(
                        std::make_unique<TestProcessor>(*trace, true, false), kSampleRate,
                        kBlockSize, localError);
                    if (!building.has_value()) {
                        fail("building the rebuilt rack failed");
                        return;
                    }
                    if (!applyBuildingPluginState(
                            *building, state, ReplacedPluginRack{previousProgram}, localError)) {
                        fail("applying the rebuilt rack state failed");
                        return;
                    }
                    auto rebuilt = std::move(*building).publish();
                    traces.push_back(std::move(trace));
                    current.store(std::move(rebuilt), std::memory_order_release);
                    rebuildCount.fetch_add(1, std::memory_order_relaxed);
                    break;
                }
            }
            ++iteration;
        }
        done.store(true, std::memory_order_release);
    });

    std::thread preview([&] {
        arrive();
        std::size_t iterations = 0;
        while (!failed.load(std::memory_order_acquire) &&
               (!done.load(std::memory_order_acquire) || iterations < kMinimumWorkerIterations)) {
            auto rack = current.load(std::memory_order_acquire);
            if (rack == nullptr) {
                fail("preview thread lost the current rack");
                return;
            }
            juce::String localError;
            if (!rack->canEditParameters(localError) ||
                !rack->enqueueParameterUpdate(0, iterations % 2 == 0 ? 0.4f : 0.9f)) {
                fail("ephemeral parameter preview was rejected");
                return;
            }
            ++iterations;
            previewProgress.fetch_add(1, std::memory_order_relaxed);
        }
    });

    std::thread query([&] {
        arrive();
        std::size_t iterations = 0;
        while (!failed.load(std::memory_order_acquire) &&
               (!done.load(std::memory_order_acquire) || iterations < kMinimumWorkerIterations)) {
            auto rack = current.load(std::memory_order_acquire);
            if (rack == nullptr) {
                fail("query thread lost the current rack");
                return;
            }
            juce::String localError;
            const auto parameters = rack->parameters();
            const auto status = rack->status();
            const auto values = rack->readParameterValues();
            const auto captured = rack->captureState(localError);
            if (parameters.size() != 1 || status.loadCount == 0 || values.size() != 1 ||
                !captured.has_value() || captured->parameterValues.size() != 1 ||
                rack->parameterCount() != 1) {
                fail("query lane read an inconsistent rack view");
                return;
            }
            ++iterations;
            queryProgress.fetch_add(1, std::memory_order_relaxed);
        }
    });

    std::thread observation([&] {
        arrive();
        std::size_t iterations = 0;
        while (!failed.load(std::memory_order_acquire) &&
               (!done.load(std::memory_order_acquire) || iterations < kMinimumWorkerIterations)) {
            auto rack = current.load(std::memory_order_acquire);
            if (rack == nullptr) {
                fail("observation thread lost the current rack");
                return;
            }
            const auto token = rack->nextEditToken();
            rack->markStateDirty();
            juce::String localError;
            const auto captured = rack->captureState(localError);
            if (token == 0 || !captured.has_value() || captured->parameterValues.size() != 1) {
                fail("editor observation capture was incomplete");
                return;
            }
            ++iterations;
            observationProgress.fetch_add(1, std::memory_order_relaxed);
        }
    });

    // Act
    while (ready.load(std::memory_order_acquire) < 5) std::this_thread::yield();
    go.store(true, std::memory_order_release);
    audio.join();
    projection.join();
    preview.join();
    query.join();
    observation.join();

    // Assert
    ASSERT_FALSE(failed.load(std::memory_order_acquire))
        << (failure.load(std::memory_order_acquire) != nullptr
                ? failure.load(std::memory_order_acquire)
                : "");
    EXPECT_GE(audioProgress.load(), kMinimumWorkerIterations);
    EXPECT_GE(queryProgress.load(), kMinimumWorkerIterations);
    EXPECT_GE(previewProgress.load(), kMinimumWorkerIterations);
    EXPECT_GE(observationProgress.load(), kMinimumWorkerIterations);
    EXPECT_GT(rebuildCount.load(), 0u);
}

}  // namespace riffra
