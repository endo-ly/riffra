#include <gtest/gtest.h>

#include <array>
#include <memory>
#include <vector>

#include "plugins/EffectRuntime.h"
#include "plugins/PluginChain.h"
#include "support/TestAudioProcessor.h"
#include "support/TestSupport.h"

namespace riffra {

class PluginChainTestPeer final {
public:
    static bool addDevice(PluginChain& chain, const juce::String& id,
                          std::unique_ptr<juce::AudioProcessor> processor, double sampleRate,
                          int blockSize, juce::String& error, bool sidechain = false) {
        auto rack = PluginRackTestPeer::install(std::move(processor), sampleRate, blockSize, error,
                                                false, sidechain);
        if (rack == nullptr) return false;
        chain.prepareBuffers(blockSize);
        PluginChain::Device device;
        device.spec = Vst3EffectSpec{id, {}, {}};
        device.effect = std::make_shared<Vst3EffectRuntime>(std::move(rack), id);
        device.sidechain = device.effect->sidechainCapability();
        chain.devices.push_back(std::move(device));
        if (sidechain) chain.prepareSidechainInput(chain.devices.back(), blockSize);
        return true;
    }

    static bool addRack(PluginChain& chain, const juce::String& id, const juce::String& path,
                        std::shared_ptr<LivePluginRack> rack, double sampleRate, int blockSize) {
        if (rack == nullptr) return false;
        chain.prepareBuffers(blockSize);
        PluginChain::Device device;
        device.spec = Vst3EffectSpec{id, path, {}};
        device.effect = std::make_shared<Vst3EffectRuntime>(rack, id);
        device.sidechain = device.effect->sidechainCapability();
        chain.devices.push_back(std::move(device));
        chain.preparedSampleRate = sampleRate;
        chain.preparedBlockSize = blockSize;
        return true;
    }

    static void setSidechainTargets(PluginChain& chain,
                                    const std::vector<SidechainSendSpec>& sidechainSends,
                                    const std::vector<juce::String>& deviceIds) {
        for (const auto& id : deviceIds) {
            PluginChain::Device device;
            device.spec = Vst3EffectSpec{id, {}, {}};
            device.sidechain = {true, true, true, 2, {}};
            chain.devices.push_back(std::move(device));
        }
        chain.sidechainTargets = PluginChain::enabledSidechainTargets(deviceIds, sidechainSends);
    }

    static juce::AudioBuffer<float>* sidechainBuffer(PluginChain& chain, const juce::String& id) {
        for (auto& device : chain.devices)
            if (effectDeviceId(device.spec) == id) return &device.sidechainBuffer;
        return nullptr;
    }
};

namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kBlockSize = 32;

std::unique_ptr<PluginChain> makeChain(std::vector<int>& order, juce::String& error,
                                       bool withTail = false) {
    auto chain = std::make_unique<PluginChain>();
    const std::array<float, 3> gains{2.0f, 3.0f, 4.0f};
    const std::array<int, 3> latencies{64, 128, 256};
    const std::array<double, 3> tails =
        withTail ? std::array<double, 3>{0.01, 0.02, 0.03} : std::array<double, 3>{0.0, 0.0, 0.0};
    for (std::size_t index = 0; index < gains.size(); ++index) {
        if (!PluginChainTestPeer::addDevice(
                *chain, "device-" + juce::String(index + 1),
                std::make_unique<TestChainProcessor>(static_cast<int>(index + 1), gains[index],
                                                     latencies[index], order, tails[index]),
                kSampleRate, kBlockSize, error))
            return {};
    }
    return chain;
}

}  // namespace

TEST(PluginChainTest, ProcessesDevicesInConfiguredOrder) {
    std::vector<int> order;
    juce::String error;
    auto chain = makeChain(order, error);
    ASSERT_NE(chain, nullptr) << error;

    std::array<float, kBlockSize> input{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    input.fill(0.125f);
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    chain->process(inputs.data(), 1, outputs.data(), 2, kBlockSize);

    EXPECT_EQ(order, (std::vector<int>{1, 2, 3}));
    EXPECT_FLOAT_EQ(outputLeft.front(), 3.0f);
    EXPECT_FLOAT_EQ(outputRight.back(), 3.0f);
}

TEST(PluginChainTest, BypassesOnlyRequestedDevice) {
    std::vector<int> order;
    juce::String error;
    auto chain = makeChain(order, error);
    ASSERT_NE(chain, nullptr) << error;
    PluginStateSpec bypassedState;
    bypassedState.bypassed = true;
    ASSERT_TRUE(chain->adopt({Vst3EffectSpec{"device-1", {}, {}},
                              Vst3EffectSpec{"device-2", {}, bypassedState},
                              Vst3EffectSpec{"device-3", {}, {}}}));

    std::array<float, kBlockSize> input{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    input.fill(0.125f);
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    chain->process(inputs.data(), 1, outputs.data(), 2, kBlockSize);

    EXPECT_EQ(order, (std::vector<int>{1, 3}));
    EXPECT_FLOAT_EQ(outputLeft.front(), 1.0f);
    EXPECT_FLOAT_EQ(outputRight.back(), 1.0f);
}

TEST(PluginChainTest, AggregatesDeviceLatencyAndTail) {
    std::vector<int> order;
    juce::String error;
    auto chain = makeChain(order, error, true);
    ASSERT_NE(chain, nullptr) << error;

    EXPECT_EQ(chain->latencySamples(), 448);
    EXPECT_EQ(chain->tailSamples(), 2'880);
}

TEST(PluginChainTest, DelaysDeviceMainInputsWithGraphOwnedAlignmentState) {
    std::vector<int> order;
    juce::String error;
    PluginChain chain;
    ASSERT_TRUE(PluginChainTestPeer::addDevice(
        chain, "device-1", std::make_unique<TestChainProcessor>(1, 1.0f, 0, order), kSampleRate,
        kBlockSize, error))
        << error;

    PluginChainAlignment alignment;
    EXPECT_FALSE(alignment.hasDelays());
    ASSERT_TRUE(alignment.prepare({"device-1"}, {{"device-1", 4}}, kBlockSize, error)) << error;
    EXPECT_TRUE(alignment.hasDelays());
    EXPECT_EQ(alignment.delaySamples("device-1"), 4);
    EXPECT_EQ(alignment.latencySamples(), 4);
    EXPECT_EQ(chain.latencySamples(), 0);

    std::array<float, 8> input{};
    std::array<float, 8> outputLeft{};
    std::array<float, 8> outputRight{};
    input[0] = 1.0f;
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    chain.process(inputs.data(), 1, outputs.data(), 2, 8, nullptr, {}, 0, false, &alignment);

    for (int sample = 0; sample < 4; ++sample) {
        EXPECT_FLOAT_EQ(outputLeft[static_cast<std::size_t>(sample)], 0.0f) << sample;
        EXPECT_FLOAT_EQ(outputRight[static_cast<std::size_t>(sample)], 0.0f) << sample;
    }
    EXPECT_FLOAT_EQ(outputLeft[4], 1.0f);
    EXPECT_FLOAT_EQ(outputRight[4], 1.0f);

    PluginChainAlignment unknown;
    EXPECT_FALSE(unknown.prepare({"device-1"}, {{"device-2", 1}}, kBlockSize, error));
    EXPECT_EQ(error, "Plugin Chain main input delay references an unknown device.");
}

TEST(PluginChainTest, DelaysMainInputsOnlyAtTheirPreparedDeviceIndex) {
    juce::String error;
    PluginChainAlignment alignment;
    ASSERT_TRUE(alignment.prepare({"device-a", "device-b"}, {{"device-b", 2}}, kBlockSize, error))
        << error;

    std::array<float, 4> left{1.0f, 2.0f, 3.0f, 4.0f};
    std::array<float, 4> right{5.0f, 6.0f, 7.0f, 8.0f};
    const std::array<const float*, 2> inputs{left.data(), right.data()};

    EXPECT_EQ(alignment.delayedDeviceInput(0, inputs.data(), 2, 4), nullptr);
    const auto* delayed = alignment.delayedDeviceInput(1, inputs.data(), 2, 4);
    ASSERT_NE(delayed, nullptr);
    EXPECT_FLOAT_EQ(delayed[0][0], 0.0f);
    EXPECT_FLOAT_EQ(delayed[1][0], 0.0f);
    EXPECT_FLOAT_EQ(delayed[0][2], 1.0f);
    EXPECT_FLOAT_EQ(delayed[1][2], 5.0f);
    EXPECT_EQ(alignment.delayedDeviceInput(2, inputs.data(), 2, 4), nullptr);
}

TEST(PluginChainTest, AppliesQueuedParameterUpdatesAcrossDirtyWordBoundary) {
    PluginChain chain;
    juce::String error;
    ASSERT_TRUE(PluginChainTestPeer::addDevice(chain, "device-state",
                                               std::make_unique<StateTestProcessor>(), kSampleRate,
                                               kBlockSize, error))
        << error;
    auto* rack = chain.findDevice("device-state");
    ASSERT_NE(rack, nullptr);
    const std::array<std::pair<int, float>, 4> queuedParameters{
        std::pair{0, 0.10f},
        std::pair{511, 0.20f},
        std::pair{512, 0.30f},
        std::pair{699, 0.40f},
    };
    for (const auto [index, value] : queuedParameters)
        ASSERT_TRUE(rack->enqueueParameterUpdate(index, value));

    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    chain.process(nullptr, 0, outputs.data(), 2, kBlockSize);
    const auto captured = rack->captureState(error);
    ASSERT_TRUE(captured.has_value()) << error;
    ASSERT_EQ(captured->parameterValues.size(), 700u);
    for (const auto [index, value] : queuedParameters) {
        const auto offset = static_cast<std::size_t>(index);
        EXPECT_NEAR(captured->parameterValues[offset], value, 0.0001f);
    }
}

TEST(PluginChainTest, AcknowledgedTokenKeepsTheRackWithoutRewritingValues) {
    // Arrange
    PluginChain prepared;
    juce::String error;
    const Vst3EffectSpec initial{"device:acknowledged", RIFFRA_TEST_EFFECT_BUNDLE_PATH, {}};
    ASSERT_TRUE(prepared.load({initial}, {}, kSampleRate, kBlockSize,
                              PluginProcessingMode::realtime, error, "test"))
        << error;
    auto* rack = prepared.findDevice("device:acknowledged");
    ASSERT_NE(rack, nullptr);
    const auto token = rack->nextEditToken();
    const auto valuesBefore = rack->readParameterValues();
    auto changed = initial;
    changed.state.acknowledgedEditToken = token;
    changed.state.parameterValues.assign(valuesBefore.size(), 0.25f);

    // Act
    PluginChain next;
    ASSERT_TRUE(next.load({changed}, {}, kSampleRate, kBlockSize, PluginProcessingMode::realtime,
                          error, "test", {}, {}, nullptr, {&prepared}))
        << error;
    ASSERT_TRUE(next.adopt({changed})) << error;

    // Assert
    EXPECT_EQ(next.findDevice("device:acknowledged"), rack);
    EXPECT_EQ(rack->status().loadCount, 1u);
    EXPECT_EQ(rack->readParameterValues(), valuesBefore);
}

TEST(PluginChainTest, UnchangedStateFileUpdatesOnlyChangedParameters) {
    // Arrange
    PluginChain prepared;
    juce::String error;
    const Vst3EffectSpec initial{"device:parameter-update", RIFFRA_TEST_EFFECT_BUNDLE_PATH, {}};
    ASSERT_TRUE(prepared.load({initial}, {}, kSampleRate, kBlockSize,
                              PluginProcessingMode::realtime, error, "test"))
        << error;
    auto* rack = prepared.findDevice("device:parameter-update");
    ASSERT_NE(rack, nullptr);
    auto changedValues = rack->readParameterValues();
    ASSERT_FALSE(changedValues.empty());
    changedValues.front() = 0.25f;
    auto changed = initial;
    changed.state.parameterValues = changedValues;

    // Act
    PluginChain next;
    ASSERT_TRUE(next.load({changed}, {}, kSampleRate, kBlockSize, PluginProcessingMode::realtime,
                          error, "test", {}, {}, nullptr, {&prepared}))
        << error;
    ASSERT_TRUE(next.adopt({changed})) << error;
    std::array<float, kBlockSize> left{};
    std::array<float, kBlockSize> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    next.process(nullptr, 0, outputs.data(), 2, kBlockSize);

    // Assert
    EXPECT_EQ(next.findDevice("device:parameter-update"), rack);
    EXPECT_EQ(rack->status().loadCount, 1u);
    const auto parameters = rack->parameters();
    ASSERT_FALSE(parameters.empty());
    EXPECT_NEAR(parameters.front().value, 0.25f, 0.001f);
}

TEST(PluginChainTest, ChangedStateFileRebuildsTheRack) {
    // Arrange
    PluginChain prepared;
    juce::String error;
    const Vst3EffectSpec initial{"device:rebuilt", RIFFRA_TEST_EFFECT_BUNDLE_PATH, {}};
    ASSERT_TRUE(prepared.load({initial}, {}, kSampleRate, kBlockSize,
                              PluginProcessingMode::realtime, error, "test"))
        << error;
    auto* rack = prepared.findDevice("device:rebuilt");
    ASSERT_NE(rack, nullptr);
    test::TemporaryDirectory directory;
    const auto stateFile = directory.get().getChildFile("rebuilt-state.vststate");
    const std::array<float, 4> values{0.25f, 0.5f, 0.0f, 0.0f};
    ASSERT_TRUE(stateFile.replaceWithData(values.data(), sizeof(values)));
    auto changed = initial;
    changed.state.stateFilePath = stateFile.getFullPathName();
    changed.state.parameterValues = {values.begin(), values.end()};

    // Act
    PluginChain next;
    ASSERT_TRUE(next.load({changed}, {}, kSampleRate, kBlockSize, PluginProcessingMode::realtime,
                          error, "test", {}, {}, nullptr, {&prepared}))
        << error;
    ASSERT_TRUE(next.adopt({changed})) << error;

    // Assert
    auto* rebuilt = next.findDevice("device:rebuilt");
    ASSERT_NE(rebuilt, nullptr);
    EXPECT_NE(rebuilt, rack);
    EXPECT_EQ(rebuilt->status().loadCount, 1u);
    EXPECT_EQ(rebuilt->persistedStateFile(), changed.state.stateFilePath);
}

TEST(PluginChainTest, RefreshesReusedDeviceLatencyWhenStagingProjection) {
    ProcessorTrace trace;
    juce::String error;
    auto rack = PluginRackTestPeer::install(std::make_unique<TestProcessor>(trace), kSampleRate,
                                            kBlockSize, error);
    ASSERT_NE(rack, nullptr) << error;
    PluginChain prepared;
    ASSERT_TRUE(PluginChainTestPeer::addRack(prepared, "device:latency", "plugin.vst3", rack,
                                             kSampleRate, kBlockSize));
    EXPECT_EQ(prepared.latencySamples(), 0);
    PluginRackTestPeer::setProcessorLatency(*rack, 128);

    PluginChain next;
    ASSERT_TRUE(next.load({Vst3EffectSpec{"device:latency", "plugin.vst3", {}}}, {}, kSampleRate,
                          kBlockSize, PluginProcessingMode::realtime, error, "test", {}, {},
                          nullptr, {&prepared}))
        << error;
    EXPECT_EQ(next.latencySamples(), 128);
}

TEST(PluginChainTest, PassesSidechainAudioOnlyToTheTargetedDevice) {
    SidechainTrace plainTrace;
    SidechainTrace targetTrace;
    juce::String error;
    PluginChain chain;
    ASSERT_TRUE(PluginChainTestPeer::addDevice(
        chain, "device-plain", std::make_unique<TestSidechainProcessor>(true, false, plainTrace),
        kSampleRate, kBlockSize, error))
        << error;
    ASSERT_TRUE(PluginChainTestPeer::addDevice(
        chain, "device-target", std::make_unique<TestSidechainProcessor>(true, false, targetTrace),
        kSampleRate, kBlockSize, error, true))
        << error;

    auto* aux = PluginChainTestPeer::sidechainBuffer(chain, "device-target");
    ASSERT_NE(aux, nullptr);
    ASSERT_EQ(aux->getNumChannels(), 2);
    juce::FloatVectorOperations::fill(aux->getWritePointer(0), 0.25f, kBlockSize);
    juce::FloatVectorOperations::fill(aux->getWritePointer(1), 0.25f, kBlockSize);

    std::array<float, kBlockSize> inputLeft{};
    std::array<float, kBlockSize> inputRight{};
    std::array<float, kBlockSize> outputLeft{};
    std::array<float, kBlockSize> outputRight{};
    inputLeft.fill(0.125f);
    inputRight.fill(0.125f);
    const std::array<const float*, 2> inputs{inputLeft.data(), inputRight.data()};
    const std::array<float*, 2> outputs{outputLeft.data(), outputRight.data()};
    chain.process(inputs.data(), 2, outputs.data(), 2, kBlockSize);

    EXPECT_EQ(plainTrace.auxBusChannels, 0);
    EXPECT_FLOAT_EQ(plainTrace.auxPeak, 0.0f);
    EXPECT_EQ(targetTrace.auxBusChannels, 1);
    EXPECT_FLOAT_EQ(targetTrace.auxPeak, 0.25f);
    EXPECT_FLOAT_EQ(outputLeft.front(), 0.375f);
    EXPECT_FLOAT_EQ(outputRight.front(), 0.375f);
}

TEST(PluginChainTest, RepreparesWhenEnabledSidechainTargetsChange) {
    const SidechainSendSpec send{"send-1", "track-1", "device-a", -6.0, SendPositionSpec::postFader,
                                 true};
    PluginChain chain;
    PluginChainTestPeer::setSidechainTargets(chain, {send}, {"device-a", "device-b"});
    EXPECT_TRUE(chain.usesSameSidechainTargets({send}));

    auto leveled = send;
    leveled.levelDb = -12.0;
    EXPECT_TRUE(chain.usesSameSidechainTargets({leveled}));

    auto disabled = send;
    disabled.enabled = false;
    EXPECT_FALSE(chain.usesSameSidechainTargets({disabled}));
    EXPECT_FALSE(chain.usesSameSidechainTargets({}));

    const SidechainSendSpec otherTarget{
        "send-2", "track-1", "device-b", 0.0, SendPositionSpec::preFader, true};
    EXPECT_FALSE(chain.usesSameSidechainTargets({send, otherTarget}));

    const SidechainSendSpec unrelatedTarget{
        "send-4", "track-1", "device-c", 0.0, SendPositionSpec::preFader, true};
    EXPECT_TRUE(chain.usesSameSidechainTargets({send, unrelatedTarget}));

    const SidechainSendSpec secondSource{
        "send-3", "track-2", "device-a", 0.0, SendPositionSpec::postFader, true};
    EXPECT_TRUE(chain.usesSameSidechainTargets({send, secondSource}));
}

}  // namespace riffra
