#include <gtest/gtest.h>

#include "support/TimelineTestSupport.h"

namespace riffra {

TEST(TimelineEngineTest, ProcessesAnInstrumentRuntimeOncePerTransportChunk) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    constexpr int kBlockSamples = 512;
    ASSERT_TRUE(loadTestSnapshot(engine, makeInstrumentSnapshot("track:live-fade"), formats,
                                 48'000.0, kBlockSamples, error))
        << error.toStdString();
    InstrumentTrace trace;
    auto instrument = PluginRackTestPeer::installInstrument(
        std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, kBlockSamples, error);
    ASSERT_NE(instrument, nullptr) << error.toStdString();
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(
        engine, "track:live-fade", "instrument:live-fade", std::move(instrument)));
    ASSERT_TRUE((engine.setLiveMidiTarget("track:live-fade", error) == RealtimeRequest::accepted));
    ASSERT_TRUE(
        (engine.enqueueTargetedMidi("track:live-fade", juce::MidiMessage::noteOn(1, 60, 0.8f),
                                    error) == RealtimeRequest::accepted));

    std::array<float, kBlockSamples> left{};
    std::array<float, kBlockSamples> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    // Act
    ASSERT_TRUE(engine.play());
    engine.mix(outputs.data(), 2, kBlockSamples);

    // Assert: the 5 ms fade splits the callback into two ranges, but the
    // stateful Instrument Runtime is advanced once for each range.
    EXPECT_EQ(trace.processBlockCount, 2);
}

TEST(TimelineEngineTest, ProcessesAnAudioEffectChainOncePerTransportChunk) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    constexpr int kBlockSamples = 512;
    ASSERT_TRUE(loadTestSnapshot(engine, makeAudioTrackSnapshot(1, true, false), formats, 48'000.0,
                                 kBlockSamples, error))
        << error.toStdString();
    ProcessorTrace trace;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackChainDevice(
        engine, "track:live", "effect:live-fade", std::make_unique<TestProcessor>(trace), 48'000.0,
        kBlockSamples, error))
        << error.toStdString();

    std::array<float, kBlockSamples> input{};
    input.fill(0.05f);
    std::array<float, kBlockSamples> left{};
    std::array<float, kBlockSamples> right{};
    const std::array<const float*, 1> inputs{input.data()};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    // Act
    ASSERT_TRUE(engine.play());
    engine.mix(inputs.data(), 1, outputs.data(), 2, kBlockSamples);

    // Assert: the live monitor input is merged before the shared effect chain,
    // so the 5 ms fade still advances that stateful chain once per range.
    EXPECT_EQ(trace.processBlockCount, 2);
}

TEST(TimelineEngineTest, LiveMidiTailIncludesEffectChainTail) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, makeInstrumentSnapshot("track:tail"), formats, 48'000.0,
                                 32, error));
    InstrumentTrace instrumentTrace;
    auto instrument = PluginRackTestPeer::installInstrument(
        std::make_unique<TestInstrumentProcessor>(instrumentTrace), 48'000.0, 32, error);
    ASSERT_NE(instrument, nullptr) << error.toStdString();
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(
        engine, "track:tail", "instrument:tail", std::move(instrument)));
    std::vector<int> effectCalls;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackChainDevice(
        engine, "track:tail", "effect:tail",
        std::make_unique<TestChainProcessor>(1, 1.0f, 0, effectCalls, 0.25), 48'000.0, 32, error))
        << error.toStdString();
    ASSERT_TRUE(TimelineEngineTestPeer::cachePluginTailForTest(engine, "track:tail"));

    std::array<float, 32> left{};
    std::array<float, 32> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};
    ASSERT_TRUE((engine.enqueueTargetedMidi("track:tail", juce::MidiMessage::noteOn(1, 60, 0.8f),
                                            error) == RealtimeRequest::accepted));
    engine.mix(outputs.data(), 2, static_cast<int>(left.size()));
    const auto callsWithNoteHeld = effectCalls.size();

    // Act
    ASSERT_TRUE((engine.enqueueTargetedMidi("track:tail", juce::MidiMessage::noteOff(1, 60),
                                            error) == RealtimeRequest::accepted));
    engine.mix(outputs.data(), 2, static_cast<int>(left.size()));
    const auto callsAtNoteOff = effectCalls.size();
    engine.mix(outputs.data(), 2, static_cast<int>(left.size()));

    // Assert
    EXPECT_GT(callsWithNoteHeld, 0u);
    EXPECT_GT(callsAtNoteOff, callsWithNoteHeld);
    EXPECT_GT(effectCalls.size(), callsAtNoteOff);
}

TEST(TimelineEngineTest, RendersBuiltInInstrumentThroughTimelineLiveAndLoopPaths) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, makeBuiltInInstrumentSnapshot("track:builtin", true, true),
                                 formats, 48'000.0, 512, error))
        << error.toStdString();

    std::vector<int> processOrder;
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackChainDevice(
        engine, "track:builtin", "effect:builtin",
        std::make_unique<TestChainProcessor>(7, 2.0f, 0, processOrder), 48'000.0, 512, error))
        << error.toStdString();

    constexpr int kBlockSamples = 512;
    std::array<float, kBlockSamples> left{};
    std::array<float, kBlockSamples> right{};
    const std::array<float*, 2> outputChannels{left.data(), right.data()};
    const auto outputMagnitude = [&] {
        return std::max(std::max(std::abs(*std::max_element(left.begin(), left.end())),
                                 std::abs(*std::min_element(left.begin(), left.end()))),
                        std::max(std::abs(*std::max_element(right.begin(), right.end())),
                                 std::abs(*std::min_element(right.begin(), right.end()))));
    };
    const auto clearOutput = [&] {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
    };

    // Act: timeline MIDI is rendered through the built-in runtime and its
    // effect chain, then a loop boundary resets and schedules it again.
    ASSERT_TRUE(engine.play());
    engine.mix(outputChannels.data(), 2, kBlockSamples);
    const auto timelinePeak = outputMagnitude();
    auto loopPeak = 0.0f;
    for (int block = 0; block < 16; ++block) {
        clearOutput();
        engine.mix(outputChannels.data(), 2, kBlockSamples);
        loopPeak = std::max(loopPeak, outputMagnitude());
    }

    // A seek must reset the built-in runtime before the next timeline note.
    ASSERT_TRUE(engine.seekToTick(0));
    ASSERT_TRUE(engine.play());
    clearOutput();
    engine.mix(outputChannels.data(), 2, kBlockSamples);
    const auto seekPeak = outputMagnitude();

    // Stopped transport still accepts targeted live MIDI, including directly
    // after stop/reset.
    ASSERT_TRUE(engine.stop());
    ASSERT_TRUE((engine.enqueueTargetedMidi("track:builtin", juce::MidiMessage::noteOn(1, 64, 0.8f),
                                            error) == RealtimeRequest::accepted))
        << error.toStdString();
    clearOutput();
    engine.mix(outputChannels.data(), 2, kBlockSamples);
    const auto livePeak = outputMagnitude();

    ASSERT_TRUE(engine.stop());
    ASSERT_TRUE((engine.enqueueTargetedMidi("track:builtin", juce::MidiMessage::noteOn(1, 67, 0.7f),
                                            error) == RealtimeRequest::accepted))
        << error.toStdString();
    clearOutput();
    engine.mix(outputChannels.data(), 2, kBlockSamples);
    const auto liveAfterStopPeak = outputMagnitude();

    // Assert
    EXPECT_GT(timelinePeak, 0.0f);
    EXPECT_GT(loopPeak, 0.0f);
    EXPECT_GT(seekPeak, 0.0f);
    EXPECT_GT(livePeak, 0.0f);
    EXPECT_GT(liveAfterStopPeak, 0.0f);
    ASSERT_FALSE(processOrder.empty());
    EXPECT_EQ(processOrder.front(), 7);
    const auto status = engine.status();
    ASSERT_TRUE(status.graph.has_value());
    EXPECT_EQ(status.graph->armedTrackIds.size(), 1u);
}

TEST(TimelineEngineTest, LoadsBuiltInInstrumentWithLongSparseControlHistory) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    auto snapshot = makeBuiltInInstrumentSnapshot("track:long-controls");
    auto& clip = snapshot.graph.tracks.front().midiClips.front();
    clip.durationTicks = 96'000;
    for (std::uint32_t index = 0; index < 900; ++index)
        clip.instrumentControlEvents.push_back({"control-" + juce::String(index),
                                                index * 100ULL,
                                                index,
                                                "modWheel",
                                                false,
                                                index % 2 == 0 ? 0.25f : 0.75f,
                                                {}});

    // Act
    const auto loaded = loadTestSnapshot(engine, snapshot, formats, 48'000.0, 512, error);

    // Assert
    ASSERT_TRUE(loaded) << error.toStdString();
    ASSERT_TRUE(engine.seekToTick(0));
    ASSERT_TRUE(engine.play());
    std::array<float, 512> left{};
    std::array<float, 512> right{};
    const std::array<float*, 2> outputChannels{left.data(), right.data()};
    engine.mix(outputChannels.data(), 2, 512);
    EXPECT_GT(juce::FloatVectorOperations::findMaximum(left.data(), 512), 0.0f);
}

TEST(TimelineEngineTest, MonitorsAudioTrackInputWhileTransportIsStopped) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;

    auto snapshot = makeTestSnapshot();
    for (const auto& [id, muted] : std::array<std::pair<const char*, bool>, 2>{
             std::pair{"track:guitar", false}, std::pair{"track:muted-guitar", true}}) {
        auto track = makeAudioTrack(id);
        track.muted = muted;
        track.monitorInput = true;
        track.audioInput = AudioInputSpec{0};
        snapshot.graph.tracks.push_back(std::move(track));
    }
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 512, error));

    constexpr int kBlockSamples = 512;
    std::array<float, kBlockSamples> input{};
    input.fill(0.05f);
    std::array<float, kBlockSamples> outputLeft{};
    std::array<float, kBlockSamples> outputRight{};
    const std::array<const float*, 1> inputChannels{input.data()};
    const std::array<float*, 2> outputChannels{outputLeft.data(), outputRight.data()};
    const auto outputMagnitude = [&] {
        return std::max(
            juce::FloatVectorOperations::findMaximum(outputLeft.data(), kBlockSamples),
            juce::FloatVectorOperations::findMaximum(outputRight.data(), kBlockSamples));
    };

    // Act: monitor the physical input without starting the transport.
    engine.mix(inputChannels.data(), 1, outputChannels.data(), 2, kBlockSamples);

    // Assert: the stopped transport still routes the Audio Track input to the
    // output, while a muted track stays silent. Pan law halves the level.
    EXPECT_GT(outputMagnitude(), 0.02f);
    EXPECT_LT(outputMagnitude(), 0.08f);

    ASSERT_TRUE(engine.play());
    std::fill(outputLeft.begin(), outputLeft.end(), 0.0f);
    std::fill(outputRight.begin(), outputRight.end(), 0.0f);
    engine.mix(inputChannels.data(), 1, outputChannels.data(), 2, kBlockSamples);
    EXPECT_GT(outputMagnitude(), 0.02f);
    EXPECT_LT(outputMagnitude(), 0.08f);
}

TEST(TimelineEngineTest, MonitorsAudioTrackInputOncePerAudioCallback) {
    // Arrange
    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    constexpr int kBlockSamples = 512;
    const auto measurePeak = [&](const int trackCount, float& peak) {
        TimelineEngine engine;
        juce::String error;
        if (!loadTestSnapshot(engine, makeAudioTrackSnapshot(trackCount, true, false), formats,
                              48'000.0, kBlockSamples, error))
            return false;
        std::array<float, kBlockSamples> input{};
        input.fill(0.05f);
        std::array<float, kBlockSamples> outputLeft{};
        std::array<float, kBlockSamples> outputRight{};
        const std::array<const float*, 1> inputChannels{input.data()};
        const std::array<float*, 2> outputChannels{outputLeft.data(), outputRight.data()};

        if (!engine.play()) return false;
        engine.mix(inputChannels.data(), 1, outputChannels.data(), 2, kBlockSamples);
        peak =
            std::max(juce::FloatVectorOperations::findMaximum(outputLeft.data(), kBlockSamples),
                     juce::FloatVectorOperations::findMaximum(outputRight.data(), kBlockSamples));
        return true;
    };
    float oneTrackPeak = 0.0f;
    float twoTrackPeak = 0.0f;
    float tenTrackPeak = 0.0f;

    // Act
    ASSERT_TRUE(measurePeak(1, oneTrackPeak));
    ASSERT_TRUE(measurePeak(2, twoTrackPeak));
    ASSERT_TRUE(measurePeak(10, tenTrackPeak));

    // Assert
    EXPECT_GT(oneTrackPeak, 0.02f);
    EXPECT_NEAR(twoTrackPeak, oneTrackPeak, 0.0001f);
    EXPECT_NEAR(tenTrackPeak, oneTrackPeak, 0.0001f);
}

TEST(TimelineEngineTest, TransportBoundariesConvergeWithoutAOneSampleCut) {
    // Arrange
    auto snapshot = makeInstrumentSnapshot("track:transport");
    snapshot.graph.tracks.front().midiClips.push_back(MidiClipSpec{
        "midi:held", 0, 3840, false, false, {{0, 4, 60, 100, 1}, {4, 3836, 60, 100, 1}}, {}});

    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, 64, error))
        << error.toStdString();
    InstrumentTrace trace;
    auto instrument = PluginRackTestPeer::installInstrument(
        std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, 64, error);
    ASSERT_NE(instrument, nullptr) << error.toStdString();
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(
        engine, "track:transport", "instrument:transport", std::move(instrument)));
    constexpr int kBlockSamples = 64;
    std::array<float, kBlockSamples> left{};
    std::array<float, kBlockSamples> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    // Act: play from a non-zero seek position and stop while the source is loud.
    ASSERT_TRUE(engine.seekToTick(4));
    ASSERT_TRUE(engine.play());
    engine.mix(outputs.data(), 2, kBlockSamples);
    const auto playStartPeak = *std::max_element(left.begin(), left.end());
    EXPECT_LT(left.front(), 0.01f);
    EXPECT_GT(playStartPeak, 0.015f);

    engine.mix(outputs.data(), 2, kBlockSamples);
    const auto previous = left.back();
    ASSERT_TRUE(engine.stop());
    std::fill(left.begin(), left.end(), 0.0f);
    std::fill(right.begin(), right.end(), 0.0f);
    engine.mix(outputs.data(), 2, kBlockSamples);
    const auto stopFirst = left.front();
    const auto stopLast = left.back();
    const auto stopStep = std::abs(stopFirst - stopLast);

    // Assert: both transitions remain audible for the short de-click and then settle.
    EXPECT_GT(previous, 0.02f);
    EXPECT_GT(stopFirst, 0.02f);
    EXPECT_GT(stopLast, 0.02f);
    EXPECT_NEAR(stopStep / stopFirst, 63.0f / 240.0f, 0.005f);
    for (int block = 0; block < 16; ++block) {
        std::fill(left.begin(), left.end(), 0.0f);
        std::fill(right.begin(), right.end(), 0.0f);
        engine.mix(outputs.data(), 2, kBlockSamples);
    }
    EXPECT_LT(std::abs(left.back()), 0.001f);

    // Act: play again from the timeline origin.
    ASSERT_TRUE(engine.seekToTick(0));
    ASSERT_TRUE(engine.play());
    std::fill(left.begin(), left.end(), 0.0f);
    engine.mix(outputs.data(), 2, kBlockSamples);

    // Assert: a non-zero first source sample still starts at zero gain and
    // reaches audible level within the short transport fade.
    EXPECT_NEAR(left.front(), 0.0f, 0.001f);
    EXPECT_GT(*std::max_element(left.begin(), left.end()), 0.005f);
}

TEST(TimelineEngineTest, SeekRestoresVst3KeyswitchAndControllerState) {
    // Arrange
    auto snapshot = makeInstrumentSnapshot("track:controls");
    MidiClipSpec clip;
    clip.id = "midi:controls";
    clip.durationTicks = 3840;
    InstrumentControlEventSpec latch;
    latch.id = "latch";
    latch.tick = 0;
    latch.type = "keySwitch";
    latch.note = 26;
    latch.latch = true;
    latch.down = true;
    clip.instrumentControlEvents.push_back(latch);
    InstrumentControlEventSpec cc;
    cc.id = "cc";
    cc.tick = 0;
    cc.type = "controlChange";
    cc.controllerNumber = 11;
    cc.controllerValue = 96;
    clip.instrumentControlEvents.push_back(cc);
    snapshot.graph.tracks.front().midiClips.push_back(std::move(clip));

    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    constexpr int kBlockSamples = 64;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, kBlockSamples, error))
        << error.toStdString();
    InstrumentTrace trace;
    auto instrument = PluginRackTestPeer::installInstrument(
        std::make_unique<TestInstrumentProcessor>(trace), 48'000.0, kBlockSamples, error);
    ASSERT_NE(instrument, nullptr) << error.toStdString();
    ASSERT_TRUE(TimelineEngineTestPeer::installTrackInstrument(
        engine, "track:controls", "instrument:controls", std::move(instrument)));
    std::array<float, kBlockSamples> left{};
    std::array<float, kBlockSamples> right{};
    const std::array<float*, 2> outputs{left.data(), right.data()};

    // Act
    ASSERT_TRUE(engine.seekToTick(100));
    ASSERT_TRUE(engine.play());
    engine.mix(outputs.data(), 2, kBlockSamples);

    // Assert: the latch pulse and the last controller are restored exactly once.
    std::vector<juce::MidiMessage> restored;
    for (const auto& message : trace.midiMessages)
        if ((message.isNoteOnOrOff() && message.getNoteNumber() == 26) ||
            (message.isController() && message.getControllerNumber() == 11))
            restored.push_back(message);
    ASSERT_EQ(restored.size(), 3u);
    EXPECT_TRUE(std::any_of(restored.begin(), restored.end(),
                            [](const auto& message) { return message.isNoteOn(); }));
    EXPECT_TRUE(std::any_of(restored.begin(), restored.end(),
                            [](const auto& message) { return message.isNoteOff(); }));
    const auto controller = std::find_if(restored.begin(), restored.end(), [](const auto& message) {
        return message.isController();
    });
    ASSERT_NE(controller, restored.end());
    EXPECT_EQ(controller->getControllerValue(), 96);
}

TEST(TimelineEngineTest, StopAdvancesThePlayheadOnlyThroughTheFadeBoundary) {
    // Arrange
    auto snapshot = makeTestSnapshot();
    snapshot.graph.metronomeEnabled = true;

    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    TimelineEngine engine;
    juce::String error;
    constexpr int kBlockSamples = 512;
    ASSERT_TRUE(loadTestSnapshot(engine, snapshot, formats, 48'000.0, kBlockSamples, error))
        << error.toStdString();
    std::array<float, kBlockSamples> output{};
    const std::array<float*, 1> outputs{output.data()};
    std::array<float, kBlockSamples> click{};
    const std::array<float*, 1> clickOutputs{click.data()};

    // Act
    ASSERT_TRUE(engine.play());
    engine.mix(outputs.data(), 1, kBlockSamples);
    const auto beforeStop = engine.status().frame.timelineSample;
    ASSERT_TRUE(engine.stop());
    output.fill(0.0f);
    engine.mix(outputs.data(), 1, kBlockSamples);
    engine.mixMetronome(clickOutputs.data(), 1, kBlockSamples);
    const auto afterStop = engine.status().frame.timelineSample;

    // Assert: the playhead advances by the 5 ms fade only, the click continues
    // through it, and later stopped callbacks hold position.
    EXPECT_EQ(afterStop - beforeStop, 240);
    EXPECT_GT(*std::max_element(click.begin(), click.begin() + 120), 0.05f);
    EXPECT_LT(std::abs(click[239]), 0.001f);
    EXPECT_LT(*std::max_element(click.begin() + 240, click.end()), 0.001f);
    engine.mix(outputs.data(), 1, kBlockSamples);
    EXPECT_EQ(engine.status().frame.timelineSample, afterStop);
}

}  // namespace riffra
