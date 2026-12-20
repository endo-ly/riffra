#include <gtest/gtest.h>

#include <array>
#include <memory>
#include <optional>
#include <thread>
#include <vector>

#include "plugins/PluginEditorHost.h"
#include "support/TestAudioProcessor.h"

namespace riffra {
namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kBlockSize = 32;

}  // namespace

TEST(PluginEditorHostTest, DefersClosingCaptureUntilAutomationRestoresStaticValues) {
    juce::ScopedJuceInitialiser_GUI initialiser;
    ProcessorTrace trace;
    juce::String error;
    auto building = PluginRackTestPeer::makeBuilding(
        std::make_unique<TestProcessor>(trace, true, true), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    ASSERT_TRUE(building->applyPersistedState(PluginStateSpec{}, error)) << error;
    auto rack = std::move(*building).publish();
    const auto initial = rack->captureState(error);
    ASSERT_TRUE(initial.has_value()) << error;
    auto parameters = rack->parameters();
    AutomationRuntime lane;
    lane.setPoints({{0, 0.9f}}, true);
    AutomationBindingFailure failure = AutomationBindingFailure::invalidParameter;
    PluginStateSpec projected;
    projected.parameterValues = initial->parameterValues;
    if (!initial->stateData.isEmpty()) projected.stateFilePath = juce::String("state.vststate");
    auto binding =
        rack->bindAutomation(*parameters[0].parameterId, lane, projected, false, failure, error);
    ASSERT_TRUE(binding.has_value()) << error;
    std::array<PluginParameterAutomation, 1> bindings{std::move(*binding)};
    std::array<float, kBlockSize> left{}, right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    std::optional<PluginStateData> captured;
    auto editor = std::make_shared<PluginEditorHost>(rack, [&](PluginStateObservation observation) {
        if (observation.isFinal) captured = observation.state;
    });
    ASSERT_TRUE(editor->open(error)) << error;
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize, nullptr, bindings, 0,
                  true);
    ASSERT_TRUE(rack->isAutomationActive());
    trace.opaqueState = 42;

    ASSERT_TRUE(editor->close());
    editor.reset();
    EXPECT_FALSE(captured.has_value());
    std::weak_ptr<LivePluginRack> retained = rack;
    rack.reset();
    auto pendingRack = retained.lock();
    ASSERT_NE(pendingRack, nullptr);
    pendingRack->restoreAutomation();
    pendingRack.reset();
    for (int attempt = 0; attempt < 100 && !captured.has_value(); ++attempt) {
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
        juce::Timer::callPendingTimersSynchronously();
    }

    ASSERT_TRUE(captured.has_value());
    ASSERT_EQ(captured->parameterValues.size(), 1u);
    EXPECT_FLOAT_EQ(captured->parameterValues[0], initial->parameterValues[0]);
    ASSERT_FALSE(captured->stateData.isEmpty());
    juce::MemoryBlock expected;
    expected.append(&trace.opaqueState, sizeof(int));
    EXPECT_EQ(captured->stateData, expected);
    EXPECT_TRUE(retained.expired());
}

TEST(PluginEditorHostTest, ComputesEditorWindowPositionCenteredAndClampedToDisplay) {
    const juce::Rectangle<int> secondaryDisplay(-1920, 0, 1920, 1040);

    EXPECT_EQ(computeEditorWindowPosition({-960, 520}, 800, 600, secondaryDisplay),
              juce::Point<int>(-1360, 220));
    EXPECT_EQ(computeEditorWindowPosition({-1850, 50}, 800, 600, secondaryDisplay),
              juce::Point<int>(-1920, 0));
    EXPECT_EQ(computeEditorWindowPosition({-50, 990}, 800, 600, secondaryDisplay),
              juce::Point<int>(-800, 440));
    EXPECT_EQ(computeEditorWindowPosition({-960, 520}, 2200, 1200, secondaryDisplay),
              juce::Point<int>(-1920, 0));
}

TEST(PluginEditorHostTest, DebouncesUserEditsAndSuppressesHostAppliedEcho) {
    juce::ScopedJuceInitialiser_GUI initialiser;
    ProcessorTrace trace;
    juce::String error;
    auto building = PluginRackTestPeer::makeBuilding(
        std::make_unique<TestProcessor>(trace, true, true), kSampleRate, kBlockSize, error);
    ASSERT_TRUE(building.has_value()) << error;
    ASSERT_TRUE(building->applyPersistedState(PluginStateSpec{}, error)) << error;
    auto rack = std::move(*building).publish();
    std::vector<PluginStateObservation> observations;
    auto editor = std::make_shared<PluginEditorHost>(rack, [&](PluginStateObservation observation) {
        observations.push_back(std::move(observation));
    });
    ASSERT_TRUE(editor->open(error)) << error;

    // Act: a host-applied projection parameter must not schedule an observation.
    ASSERT_TRUE(rack->enqueueParameterUpdate(0, 0.75f));
    std::array<float, kBlockSize> left{}, right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    rack->process(nullptr, 0, nullptr, 0, outputs.data(), 2, kBlockSize);
    for (int attempt = 0; attempt < 45; ++attempt) {
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
        juce::Timer::callPendingTimersSynchronously();
    }
    EXPECT_TRUE(observations.empty());

    // Act: a user edit is debounced into one observation with a fresh edit token.
    PluginRackTestPeer::setParameterNotifyingHost(*rack, 0, 0.8f);
    for (int attempt = 0; attempt < 45; ++attempt) {
        std::this_thread::sleep_for(std::chrono::milliseconds(10));
        juce::Timer::callPendingTimersSynchronously();
    }
    ASSERT_EQ(observations.size(), 1u);
    EXPECT_FALSE(observations.front().isFinal);
    EXPECT_GT(observations.front().editToken, 0u);
    ASSERT_TRUE(observations.front().state.has_value());
    ASSERT_FALSE(observations.front().state->parameterValues.empty());
    EXPECT_NEAR(observations.front().state->parameterValues[0], 0.8f, 0.0001f);

    // Act: closing emits one final observation.
    ASSERT_TRUE(editor->close());
    ASSERT_EQ(observations.size(), 2u);
    EXPECT_TRUE(observations.back().isFinal);
    EXPECT_GT(observations.back().editToken, observations.front().editToken);
    EXPECT_TRUE(observations.back().sourcePluginPath == rack->identity().path);
    editor.reset();
}

}  // namespace riffra
