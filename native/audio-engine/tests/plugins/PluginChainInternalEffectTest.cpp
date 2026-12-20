#include <gtest/gtest.h>

#include <array>
#include <cmath>
#include <cstddef>
#include <vector>

#include "effects/InternalEffectTestSupport.h"
#include "plugins/PluginChain.h"

namespace riffra {
namespace {

constexpr double kSampleRate = 48'000.0;
constexpr int kBlockSize = 64;

using effects::test::nativeEffect;
using effects::test::projectedType;

InternalEffectTypeSpec eqType() {
    return projectedType({effects::InternalEffectKind::eq, effects::InternalEffectMode::none});
}

InternalEffectTypeSpec utilityType() {
    return projectedType({effects::InternalEffectKind::utility, effects::InternalEffectMode::none});
}

Vst3EffectSpec pluginDevice(const juce::String& id) {
    return Vst3EffectSpec{id, RIFFRA_TEST_EFFECT_BUNDLE_PATH, {}};
}

/// Peak of the last of several blocks rendered from a steady input, so every
/// smoother and plugin ramp has settled.
float renderedPeak(PluginChain& chain, const float input) {
    std::array<float, kBlockSize> source{};
    std::array<float, kBlockSize> left{};
    std::array<float, kBlockSize> right{};
    source.fill(input);
    const std::array<const float*, 1> inputs{source.data()};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    for (auto block = 0; block < 16; ++block)
        chain.process(inputs.data(), 1, outputs.data(), 2, kBlockSize);
    return std::max(std::abs(left.back()), std::abs(right.back()));
}

TEST(PluginChainInternalEffectTest, KeepsAdjacentPluginsLoadedWhenANativeParameterChanges) {
    // Arrange
    auto eqValues = effects::test::defaultValues(eqType());
    eqValues[effects::test::parameterIndex(eqType(), "output_db")] = 0.0;
    PluginChain prepared;
    juce::String error;
    ASSERT_TRUE(prepared.load(
        {pluginDevice("fx:plugin"), nativeEffect("fx:native", eqType(), std::move(eqValues))}, {},
        kSampleRate, kBlockSize, PluginProcessingMode::realtime, error, "test"))
        << error;
    auto* const rack = prepared.findDevice("fx:plugin");
    ASSERT_NE(rack, nullptr);
    const auto loads = rack->status().loadCount;
    auto* const nativeRuntime = prepared.findInternalEffect("fx:native");
    ASSERT_NE(nativeRuntime, nullptr);
    const auto before = renderedPeak(prepared, 0.25f);

    // Act: the projection only changes the native parameter.
    auto changed = effects::test::defaultValues(eqType());
    changed[effects::test::parameterIndex(eqType(), "output_db")] = -12.0;
    const std::vector<EffectDeviceSpec> changedProjection{
        pluginDevice("fx:plugin"), nativeEffect("fx:native", eqType(), std::move(changed))};
    PluginChain next;
    ASSERT_TRUE(next.load(changedProjection, {}, kSampleRate, kBlockSize,
                          PluginProcessingMode::realtime, error, "test", {}, {}, nullptr,
                          {&prepared}))
        << error;
    ASSERT_TRUE(next.adopt(changedProjection)) << error;

    // Assert: no plugin reload, and the native instance keeps its analysis state.
    EXPECT_EQ(next.findDevice("fx:plugin"), rack);
    EXPECT_EQ(rack->status().loadCount, loads);
    EXPECT_EQ(next.findInternalEffect("fx:native"), nativeRuntime);
    EXPECT_NEAR(renderedPeak(next, 0.25f), before * 0.2512f, before * 0.02f);

    // Act / Assert: toggling native bypass also keeps the adjacent plugin loaded.
    auto bypassed = effects::test::defaultValues(eqType());
    bypassed[effects::test::parameterIndex(eqType(), "output_db")] = -12.0;
    const std::vector<EffectDeviceSpec> bypassedProjection{
        pluginDevice("fx:plugin"), nativeEffect("fx:native", eqType(), std::move(bypassed), true)};
    PluginChain bypassedChain;
    ASSERT_TRUE(bypassedChain.load(bypassedProjection, {}, kSampleRate, kBlockSize,
                                   PluginProcessingMode::realtime, error, "test", {}, {}, nullptr,
                                   {&next}))
        << error;
    ASSERT_TRUE(bypassedChain.adopt(bypassedProjection)) << error;
    EXPECT_EQ(bypassedChain.findDevice("fx:plugin"), rack);
    EXPECT_EQ(rack->status().loadCount, loads);
    EXPECT_EQ(bypassedChain.findInternalEffect("fx:native"), nativeRuntime);
}

TEST(PluginChainInternalEffectTest, ReplacesOnlyTheNativeDeviceWhenItsTypeChanges) {
    // Arrange
    PluginChain prepared;
    juce::String error;
    ASSERT_TRUE(
        prepared.load({pluginDevice("fx:first"),
                       nativeEffect("fx:native", eqType(), effects::test::defaultValues(eqType())),
                       pluginDevice("fx:second")},
                      {}, kSampleRate, kBlockSize, PluginProcessingMode::realtime, error, "test"))
        << error;
    auto* const first = prepared.findDevice("fx:first");
    auto* const second = prepared.findDevice("fx:second");
    ASSERT_NE(first, nullptr);
    ASSERT_NE(second, nullptr);
    const auto firstLoads = first->status().loadCount;
    const auto secondLoads = second->status().loadCount;
    ASSERT_NE(prepared.findInternalEffect("fx:native"), nullptr);

    // Act: the device keeps its id but runs another catalog entry.
    const std::vector<EffectDeviceSpec> changedProjection{
        pluginDevice("fx:first"),
        nativeEffect("fx:native", utilityType(), effects::test::defaultValues(utilityType())),
        pluginDevice("fx:second")};
    PluginChain next;
    ASSERT_TRUE(next.load(changedProjection, {}, kSampleRate, kBlockSize,
                          PluginProcessingMode::realtime, error, "test", {}, {}, nullptr,
                          {&prepared}))
        << error;
    ASSERT_TRUE(next.adopt(changedProjection)) << error;

    // Assert
    EXPECT_EQ(next.findDevice("fx:first"), first);
    EXPECT_EQ(next.findDevice("fx:second"), second);
    EXPECT_EQ(first->status().loadCount, firstLoads);
    EXPECT_EQ(second->status().loadCount, secondLoads);
    ASSERT_NE(next.findInternalEffect("fx:native"), nullptr);
    EXPECT_EQ(next.findInternalEffect("fx:native")->catalog().type.kind,
              effects::InternalEffectKind::utility);
}

TEST(PluginChainInternalEffectTest, AdoptsAProjectionWithoutReloadingAnything) {
    // Arrange
    PluginChain chain;
    juce::String error;
    auto values = effects::test::defaultValues(eqType());
    values[effects::test::parameterIndex(eqType(), "output_db")] = 0.0;
    ASSERT_TRUE(chain.load(
        {pluginDevice("fx:plugin"), nativeEffect("fx:native", eqType(), std::move(values))}, {},
        kSampleRate, kBlockSize, PluginProcessingMode::realtime, error, "test"))
        << error;
    auto* const rack = chain.findDevice("fx:plugin");
    ASSERT_NE(rack, nullptr);
    const auto loads = rack->status().loadCount;
    const auto before = renderedPeak(chain, 0.25f);

    // Act
    auto changed = effects::test::defaultValues(eqType());
    changed[effects::test::parameterIndex(eqType(), "output_db")] = -12.0;
    ASSERT_TRUE(chain.adopt(
        {pluginDevice("fx:plugin"), nativeEffect("fx:native", eqType(), std::move(changed))}));

    // Assert
    EXPECT_EQ(rack->status().loadCount, loads);
    EXPECT_NEAR(renderedPeak(chain, 0.25f), before * 0.2512f, before * 0.02f);
    EXPECT_FALSE(
        chain.adopt({nativeEffect("fx:native", eqType(), effects::test::defaultValues(eqType()))}));
}

TEST(PluginChainInternalEffectTest, PreparesASidechainInputForANativeCompressor) {
    // Arrange
    const auto compressorType = projectedType(
        {effects::InternalEffectKind::compressor, effects::InternalEffectMode::clean});
    PluginChain chain;
    juce::String error;
    const SidechainSendSpec send{
        "send-1", "track:source", "fx:compressor", 0.0, SendPositionSpec::postFader, true};
    ASSERT_TRUE(chain.load({nativeEffect("fx:compressor", compressorType,
                                         effects::test::defaultValues(compressorType))},
                           {send}, kSampleRate, kBlockSize, PluginProcessingMode::realtime, error,
                           "test"))
        << error;
    ASSERT_NE(chain.sidechainBuffer("fx:compressor"), nullptr);

    // Act: a quiet main input is compressed by a loud auxiliary input.
    auto quiet = effects::test::sine(kBlockSize, kSampleRate, 1000.0, 0.001);
    auto loud = effects::test::sine(kBlockSize, kSampleRate, 1000.0, 0.5);
    auto* const auxiliary = chain.sidechainBuffer("fx:compressor");
    std::array<float, kBlockSize> left{};
    std::array<float, kBlockSize> right{};
    const std::array<const float*, 2> inputs{quiet.left.data(), quiet.right.data()};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    std::vector<InternalEffectMeter> meters;
    for (auto block = 0; block < 40; ++block) {
        std::copy(loud.left.begin(), loud.left.end(), auxiliary->getWritePointer(0));
        std::copy(loud.right.begin(), loud.right.end(), auxiliary->getWritePointer(1));
        chain.process(inputs.data(), 2, outputs.data(), 2, kBlockSize);
        meters = chain.consumeInternalEffectMeters();
    }

    // Assert
    ASSERT_EQ(meters.size(), 1u);
    EXPECT_EQ(meters.front().deviceId, juce::String("fx:compressor"));
    EXPECT_LT(meters.front().peakDb, -4.0f);
}

}  // namespace
}  // namespace riffra
