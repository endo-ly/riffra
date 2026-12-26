#include <gtest/gtest.h>

#include <array>
#include <vector>

#include "timeline/MidiScheduler.h"

namespace riffra {
namespace {

MidiClipSpec makeClip() {
    MidiClipSpec clip;
    clip.durationTicks = 4;
    clip.notes.push_back({0, 4, 60, 100, 1});
    clip.events.push_back({MidiEventKindSpec::controlChange, 1, 1, 7, 100});
    clip.events.push_back({MidiEventKindSpec::pitchBend, 2, 1, 0, 64});
    clip.events.push_back({MidiEventKindSpec::channelPressure, 3, 1, 80, 0});
    return clip;
}

void schedule(const std::vector<CompiledMidiClip>& clips, const std::int64_t start,
              const int sampleCount, juce::MidiBuffer& buffer, const bool restoreControls = false) {
    std::vector<MidiEventRef> refs;
    MidiScheduler::schedule(clips, start, sampleCount, buffer, refs, restoreControls);
}

std::vector<juce::MidiMessage> scheduledMessages(const CompiledMidiClip& clip,
                                                 const std::int64_t start, const int sampleCount) {
    juce::MidiBuffer buffer;
    schedule({clip}, start, sampleCount, buffer);
    std::vector<juce::MidiMessage> messages;
    for (const auto metadata : buffer) messages.push_back(metadata.getMessage());
    return messages;
}

TEST(MidiSchedulerTest, CompilesAndSortsPreparedTimelineEvents) {
    MidiClipSpec source = makeClip();
    MidiCompileOptions options;
    CompiledMidiClip compiled;
    juce::String error;

    ASSERT_TRUE(MidiScheduler::compile(
        source, options, TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}}, 10.0, compiled, error));
    ASSERT_EQ(compiled.lengthSamples, 4);
    ASSERT_EQ(compiled.events.size(), 5u);
    EXPECT_TRUE(compiled.events[0].message.isNoteOn());
    EXPECT_TRUE(compiled.events[1].message.isController());
    EXPECT_TRUE(compiled.events[2].message.isPitchWheel());
    EXPECT_TRUE(compiled.events[3].message.isChannelPressure());
    EXPECT_TRUE(compiled.events[4].message.isNoteOff());
    EXPECT_EQ(compiled.events[4].sampleOffset, 4);
}

TEST(MidiSchedulerTest, PreparedNoteMappingIsSharedByNormalAndInternalInstrumentEvents) {
    InstrumentMidiSpec settings;
    settings.transposeSemitones = 12;
    settings.playableNotes = PlayableNotesSpec{PlayableNotesKindSpec::range, 60, 96, {}};
    settings.keyswitches.push_back({24, "Sustain"});
    const MidiNoteTransform transform(settings);
    MidiClipSpec source;
    MidiCompileOptions options;
    source.durationTicks = 960;
    source.notes = {{0, 120, 60, 100, 1}, {240, 120, 24, 100, 1}, {480, 120, 120, 100, 1}};
    const TimelineTimebase timebase{10, {{0, 60.0}}, {{0, 4, 4}}};

    CompiledMidiClip midi;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, options, timebase, 10.0, midi, error, &transform))
        << error.toStdString();
    std::vector<int> midiNotes;
    for (const auto& event : midi.events)
        if (event.message.isNoteOn() || event.message.isNoteOff())
            midiNotes.push_back(event.message.getNoteNumber());
    EXPECT_EQ(midiNotes, (std::vector<int>{72, 72, 24, 24}));

    options.directInstrumentEvents = true;
    CompiledMidiClip internal;
    ASSERT_TRUE(
        MidiScheduler::compile(source, options, timebase, 10.0, internal, error, &transform))
        << error.toStdString();
    std::vector<int> internalNotes;
    for (const auto& event : internal.events)
        if (event.instrumentEvent && (event.instrumentEvent->event_type == SONALLOY_EVENT_NOTE_ON ||
                                      event.instrumentEvent->event_type == SONALLOY_EVENT_NOTE_OFF))
            internalNotes.push_back(event.instrumentEvent->note_number);
    EXPECT_EQ(internalNotes, (std::vector<int>{72, 72, 24, 24}));
}

TEST(MidiSchedulerTest, EmitsClippedNoteOffAtClipBoundaryAfterSeek) {
    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(
        makeClip(), {}, TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}}, 10.0, compiled, error));

    const auto messages = scheduledMessages(compiled, 4, 1);

    ASSERT_EQ(messages.size(), 1u);
    EXPECT_TRUE(messages.front().isNoteOff());
}

TEST(MidiSchedulerTest, EmitsLoopBoundaryOffBeforeTheNextLoopOn) {
    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(makeClip(), {.loop = true},
                                       TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}}, 10.0,
                                       compiled, error));

    const auto messages = scheduledMessages(compiled, 4, 1);

    ASSERT_EQ(messages.size(), 2u);
    EXPECT_TRUE(messages[0].isNoteOff());
    EXPECT_TRUE(messages[1].isNoteOn());
}

TEST(MidiSchedulerTest, CalculatesDensityInsteadOfTotalClipEventCount) {
    CompiledMidiClip distributed;
    distributed.lengthSamples = 2'000;
    for (std::int64_t offset = 0; offset < 2'000; ++offset)
        distributed.events.push_back(
            {offset, InstrumentEventCategory::control,
             juce::MidiMessage::controllerEvent(1, 1, static_cast<int>(offset % 127))});

    CompiledMidiClip dense;
    dense.lengthSamples = 2'000;
    for (std::int64_t offset = 400; offset < 1'500; ++offset)
        dense.events.push_back(
            {offset, InstrumentEventCategory::control,
             juce::MidiMessage::controllerEvent(1, 1, static_cast<int>(offset % 127))});

    CompiledMidiClip burst;
    burst.lengthSamples = 2'000;
    for (int index = 0; index < 1'100; ++index)
        burst.events.push_back({400, InstrumentEventCategory::control,
                                juce::MidiMessage::controllerEvent(1, 1, index % 127)});

    EXPECT_EQ(MidiScheduler::maximumEventsPerBlock({distributed}, 4), 4u);
    EXPECT_EQ(MidiScheduler::maximumEventsPerBlock({dense}, 256), 256u);
    EXPECT_EQ(MidiScheduler::maximumEventsPerBlock({burst}, 256), 1'100u);
}

TEST(MidiSchedulerTest, CountsDistinctRestoredControlsInsteadOfClipHistory) {
    // Arrange
    MidiClipSpec source;
    source.durationTicks = 96'000;
    for (std::uint32_t index = 0; index < 900; ++index)
        source.instrumentControlEvents.push_back({"param-" + juce::String(index), index * 100ULL,
                                                  index, "parameterChange", false, 0.5f,
                                                  "vibratoDepth"});
    for (std::uint32_t index = 0; index < 3; ++index)
        source.instrumentControlEvents.push_back({"bend-" + juce::String(index),
                                                  90'000ULL + index,
                                                  900u + index,
                                                  "pitchBend",
                                                  false,
                                                  0.0f,
                                                  {}});
    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, {.directInstrumentEvents = true},
                                       TimelineTimebase{960, {{0, 120.0}}, {{0, 4, 4}}}, 48'000.0,
                                       compiled, error));

    // Assert
    EXPECT_EQ(MidiScheduler::maximumRestoredInstrumentControls({compiled}), 2u);
}

TEST(MidiSchedulerTest, CalculatesDensityAcrossSeparatedClipsUsingAbsoluteSamples) {
    std::vector<CompiledMidiClip> clips;
    for (int index = 0; index < 1'000; ++index) {
        CompiledMidiClip clip;
        clip.startSample = static_cast<std::int64_t>(index) * 512;
        clip.lengthSamples = 128;
        clip.events.push_back({0, InstrumentEventCategory::control,
                               juce::MidiMessage::controllerEvent(1, 1, index % 127)});
        clip.events.push_back({1, InstrumentEventCategory::control,
                               juce::MidiMessage::controllerEvent(1, 2, index % 127)});
        clips.push_back(std::move(clip));
    }

    EXPECT_EQ(MidiScheduler::maximumEventsPerBlock(clips, 256), 2u);
}

TEST(MidiSchedulerTest, CalculatesDensityAcrossLoopClipsUsingAbsolutePhase) {
    CompiledMidiClip first;
    first.lengthSamples = 16;
    first.loop = true;
    first.events.push_back(
        {0, InstrumentEventCategory::control, juce::MidiMessage::controllerEvent(1, 1, 1)});

    CompiledMidiClip second;
    second.startSample = 8;
    second.lengthSamples = 16;
    second.loop = true;
    second.events.push_back(
        {0, InstrumentEventCategory::control, juce::MidiMessage::controllerEvent(1, 1, 2)});

    EXPECT_EQ(MidiScheduler::maximumEventsPerBlock({first, second}, 4), 1u);
}

TEST(MidiSchedulerTest, PreservesDenseBlocksAfterPrepareCapacityIsCalculated) {
    CompiledMidiClip compiled;
    compiled.startSample = 0;
    compiled.lengthSamples = 512;
    for (std::int64_t offset = 0; offset < 300; ++offset)
        compiled.events.push_back(
            {offset, InstrumentEventCategory::control,
             juce::MidiMessage::controllerEvent(1, 1, static_cast<int>(offset % 127))});

    juce::MidiBuffer buffer;
    const auto capacity = MidiScheduler::maximumEventsPerBlock({compiled}, 512);
    ASSERT_TRUE(MidiScheduler::prepareBuffer(buffer, capacity));
    schedule({compiled}, 0, 512, buffer);

    std::size_t eventCount = 0;
    for (const auto metadata : buffer) ++eventCount;
    EXPECT_EQ(eventCount, 300u);
}

TEST(MidiSchedulerTest, PreservesOverlappingNoteIdsPreciseControlsAndClipEndpoint) {
    MidiClipSpec source;
    MidiCompileOptions options;
    source.durationTicks = 3840;
    options.directInstrumentEvents = true;
    source.notes = {{480, 1440, 60, 90, 2}, {960, 1440, 60, 100, 2}};
    source.instrumentControlEvents = {{"bend", 1920, 2, "pitchBend", false, 0.12345f, {}},
                                      {"sustain", 3840, 3, "sustainPedal", false, 0.0f, {}}};
    TimelineTimebase timebase{960, {{0, 120.0}, {1920, 90.0}}, {{0, 4, 4}, {1920, 3, 4}}};
    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, options, timebase, 48000.0, compiled, error))
        << error;
    std::array<SonalloyEvent, 8> events{};
    std::array<InstrumentEventOrder, 8> ordering{};
    const auto count = MidiScheduler::scheduleInstrumentEvents({compiled}, 0, 112001, events.data(),
                                                               ordering.data(), events.size());
    ASSERT_EQ(count, 6u);
    EXPECT_EQ(events[0].note_id, 0u);
    EXPECT_EQ(events[1].note_id, 1u);
    EXPECT_EQ(events[2].event_type, SONALLOY_EVENT_NOTE_OFF);
    EXPECT_EQ(events[2].note_id, 0u);
    EXPECT_EQ(events[2].sample_offset, 48000u);
    EXPECT_FLOAT_EQ(events[3].value, 0.12345f);
    EXPECT_EQ(events[4].note_id, 1u);
    EXPECT_EQ(events[4].sample_offset, 64000u);
    EXPECT_EQ(events[5].event_type, SONALLOY_EVENT_SUSTAIN);
    EXPECT_EQ(events[5].sample_offset, 112000u);
}

TEST(MidiSchedulerTest, OrdersAdjacentClipsAndAllocatesDifferentLoopNoteIds) {
    MidiClipSpec source;
    MidiCompileOptions options;
    source.durationTicks = 960;
    options.directInstrumentEvents = true;
    options.loop = true;
    source.notes = {{0, 960, 60, 100, 1}};
    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(
        MidiScheduler::compile(source, options, TimelineTimebase{}, 48000.0, compiled, error));
    compiled.noteIdStride = 1;
    std::array<SonalloyEvent, 8> events{};
    std::array<InstrumentEventOrder, 8> ordering{};
    auto count = MidiScheduler::scheduleInstrumentEvents({compiled}, 24000, 1, events.data(),
                                                         ordering.data(), events.size());
    ASSERT_EQ(count, 2u);
    EXPECT_EQ(events[0].event_type, SONALLOY_EVENT_NOTE_OFF);
    EXPECT_EQ(events[0].note_id, 0u);
    EXPECT_EQ(events[1].event_type, SONALLOY_EVENT_NOTE_ON);
    EXPECT_EQ(events[1].note_id, 1u);
    auto next = compiled;
    next.loop = false;
    next.startSample = 24000;
    next.startTick = 960;
    compiled.loop = false;
    count = MidiScheduler::scheduleInstrumentEvents({next, compiled}, 24000, 1, events.data(),
                                                    ordering.data(), events.size());
    ASSERT_EQ(count, 2u);
    EXPECT_EQ(events[0].event_type, SONALLOY_EVENT_NOTE_OFF);
    EXPECT_EQ(events[1].event_type, SONALLOY_EVENT_NOTE_ON);
}

TEST(MidiSchedulerTest, ParameterRampUsesVariablePpqTempoMapAndRestoresSeekState) {
    MidiClipSpec source;
    MidiCompileOptions options;
    source.durationTicks = 13440;
    options.directInstrumentEvents = true;
    source.instrumentControlEvents = {
        {"ramp", 0, 0, "parameterRamp", false, 0.25f, "tone", 0.75f, 6720}};
    TimelineTimebase timebase{3360, {{0, 120.0}, {3360, 60.0}}, {{0, 4, 4}}};
    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, options, timebase, 48000.0, compiled, error))
        << error;
    ASSERT_EQ(compiled.events.size(), 1u);
    EXPECT_FLOAT_EQ(compiled.events[0].instrumentEvent->start_value, 0.25f);
    EXPECT_FLOAT_EQ(compiled.events[0].instrumentEvent->value, 0.75f);
    EXPECT_EQ(compiled.events[0].instrumentEvent->duration_frames, 72000u);
    std::array<SonalloyEvent, 4> events{};
    std::array<InstrumentEventOrder, 4> ordering{};
    auto count = MidiScheduler::scheduleInstrumentEvents({compiled}, 36000, 256, events.data(),
                                                         ordering.data(), events.size(), true);
    ASSERT_EQ(count, 1u);
    EXPECT_EQ(events[0].event_type, SONALLOY_EVENT_PARAMETER_RAMP);
    EXPECT_FLOAT_EQ(events[0].start_value, 0.5f);
    EXPECT_FLOAT_EQ(events[0].value, 0.75f);
    EXPECT_EQ(events[0].duration_frames, 36000u);
    count = MidiScheduler::scheduleInstrumentEvents({compiled}, 80000, 256, events.data(),
                                                    ordering.data(), events.size(), true);
    ASSERT_EQ(count, 1u);
    EXPECT_EQ(events[0].event_type, SONALLOY_EVENT_PARAMETER_CHANGE);
    EXPECT_FLOAT_EQ(events[0].value, 0.75f);
}

TEST(MidiSchedulerTest, RestoresLoopControlsFromPreviousIterationAndContinuesCurrentRamp) {
    MidiClipSpec source;
    MidiCompileOptions options;
    source.durationTicks = 1920;
    options.loop = true;
    options.directInstrumentEvents = true;
    source.instrumentControlEvents = {
        {"ramp", 1536, 0, "parameterRamp", false, 0.2f, "tone", 0.8f, 192},
        {"change", 1536, 1, "parameterChange", false, 0.8f, "level"}};
    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(
        MidiScheduler::compile(source, options, TimelineTimebase{}, 48000.0, compiled, error))
        << error;
    for (auto& event : compiled.events)
        event.instrumentEvent->parameter_handle = event.parameter == "tone" ? 7 : 8;
    std::array<SonalloyEvent, 4> events{};
    std::array<InstrumentEventOrder, 4> ordering{};

    EXPECT_EQ(MidiScheduler::scheduleInstrumentEvents({compiled}, 9600, 256, events.data(),
                                                      ordering.data(), events.size(), true),
              0u);
    for (const auto sample : {48000, 57600, 88800}) {
        const auto count = MidiScheduler::scheduleInstrumentEvents(
            {compiled}, sample, 256, events.data(), ordering.data(), events.size(), true);
        ASSERT_EQ(count, 2u);
        const auto ramp =
            std::find_if(events.begin(), events.begin() + count,
                         [](const auto& event) { return event.parameter_handle == 7; });
        const auto change =
            std::find_if(events.begin(), events.begin() + count,
                         [](const auto& event) { return event.parameter_handle == 8; });
        ASSERT_NE(ramp, events.begin() + count);
        ASSERT_NE(change, events.begin() + count);
        EXPECT_FLOAT_EQ(change->value, 0.8f);
        if (sample == 88800) {
            EXPECT_EQ(ramp->event_type, SONALLOY_EVENT_PARAMETER_RAMP);
            EXPECT_FLOAT_EQ(ramp->start_value, 0.5f);
            EXPECT_FLOAT_EQ(ramp->value, 0.8f);
            EXPECT_EQ(ramp->duration_frames, 2400u);
        } else {
            EXPECT_EQ(ramp->event_type, SONALLOY_EVENT_PARAMETER_CHANGE);
            EXPECT_FLOAT_EQ(ramp->value, 0.8f);
        }
    }
}

TEST(MidiSchedulerTest, RestoresLatestParameterAcrossClipsByTimeClipAndSourceOrder) {
    const auto clip = [](const std::int64_t start, const std::uint32_t sourceOrder,
                         const float value) {
        CompiledMidiClip result;
        result.startSample = start;
        result.startTick = static_cast<std::uint64_t>(start);
        result.durationTicks = 100;
        result.lengthSamples = 100;
        SonalloyEvent control{};
        control.event_type = SONALLOY_EVENT_PARAMETER_CHANGE;
        control.parameter_handle = 7;
        control.value = value;
        result.events.push_back(
            {0, InstrumentEventCategory::control, {}, 0, sourceOrder, control, {}});
        return result;
    };
    const auto old = clip(100, 9, 0.2f);
    const auto recent = clip(200, 0, 0.8f);
    std::array<SonalloyEvent, 4> events{};
    std::array<InstrumentEventOrder, 4> ordering{};

    for (const auto& clips : {std::vector{recent, old}, std::vector{old, recent}}) {
        const auto count = MidiScheduler::scheduleInstrumentEvents(
            clips, 300, 16, events.data(), ordering.data(), events.size(), true);
        ASSERT_EQ(count, 1u);
        EXPECT_FLOAT_EQ(events[0].value, 0.8f);
    }
    const std::vector tied{recent, clip(200, 0, 0.6f)};
    ASSERT_EQ(MidiScheduler::scheduleInstrumentEvents(tied, 200, 1, events.data(), ordering.data(),
                                                      events.size()),
              2u);
    EXPECT_FLOAT_EQ(events[1].value, 0.6f);
    ASSERT_EQ(MidiScheduler::scheduleInstrumentEvents(tied, 300, 1, events.data(), ordering.data(),
                                                      events.size(), true),
              1u);
    EXPECT_FLOAT_EQ(events[0].value, 0.6f);

    auto sameClip = clip(200, 0, 0.6f);
    sameClip.events.push_back(clip(200, 1, 0.9f).events.front());
    ASSERT_EQ(MidiScheduler::scheduleInstrumentEvents({sameClip}, 300, 1, events.data(),
                                                      ordering.data(), events.size(), true),
              1u);
    EXPECT_FLOAT_EQ(events[0].value, 0.9f);
}

TEST(MidiSchedulerTest, CompilesVst3KeyswitchesAndCcBeforeNormalNotes) {
    MidiClipSpec source;
    source.durationTicks = 4;
    source.notes.push_back({0, 4, 60, 100, 1});
    InstrumentControlEventSpec hold;
    hold.id = "hold";
    hold.tick = 0;
    hold.type = "keySwitch";
    hold.note = 24;
    hold.down = true;
    source.instrumentControlEvents.push_back(hold);
    InstrumentControlEventSpec latch;
    latch.id = "latch";
    latch.tick = 0;
    latch.type = "keySwitch";
    latch.note = 26;
    latch.latch = true;
    latch.down = true;
    source.instrumentControlEvents.push_back(latch);
    InstrumentControlEventSpec cc;
    cc.id = "cc";
    cc.tick = 0;
    cc.type = "controlChange";
    cc.controllerNumber = 11;
    cc.controllerValue = 96;
    source.instrumentControlEvents.push_back(cc);

    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, {}, TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}},
                                       10.0, compiled, error))
        << error.toStdString();
    ASSERT_EQ(compiled.events.size(), 6u);
    const auto& events = compiled.events;
    EXPECT_TRUE(events[0].message.isNoteOn() && events[0].message.getNoteNumber() == 24);
    EXPECT_TRUE(events[1].message.isNoteOn() && events[1].message.getNoteNumber() == 26);
    EXPECT_TRUE(events[2].message.isController() && events[2].message.getControllerNumber() == 11 &&
                events[2].message.getControllerValue() == 96);
    EXPECT_TRUE(events[3].message.isNoteOn() && events[3].message.getNoteNumber() == 60);
    EXPECT_TRUE(events[4].message.isNoteOff() && events[4].message.getNoteNumber() == 26);
    EXPECT_EQ(events[4].sampleOffset, 1);
    EXPECT_TRUE(events[5].message.isNoteOff() && events[5].message.getNoteNumber() == 60);

    CompiledMidiClip highPpq;
    ASSERT_TRUE(MidiScheduler::compile(
        source, {}, TimelineTimebase{30720, {{0, 240.0}}, {{0, 4, 4}}}, 48000.0, highPpq, error))
        << error.toStdString();
    juce::MidiBuffer highPpqBuffer;
    schedule({highPpq}, 0, 2, highPpqBuffer);
    std::vector<std::pair<int, bool>> latchPulse;
    for (const auto metadata : highPpqBuffer) {
        const auto message = metadata.getMessage();
        if (message.isNoteOnOrOff() && message.getNoteNumber() == 26)
            latchPulse.emplace_back(metadata.samplePosition, message.isNoteOn());
    }
    EXPECT_EQ(latchPulse, (std::vector<std::pair<int, bool>>{{0, true}, {1, false}}));
}

TEST(MidiSchedulerTest, RestoresVst3ControlStateAfterSeek) {
    MidiClipSpec source;
    source.durationTicks = 8;
    const auto control = [](const std::uint64_t tick, const char* id) {
        InstrumentControlEventSpec event;
        event.id = id;
        event.tick = tick;
        return event;
    };
    auto hold = control(0, "hold");
    hold.type = "keySwitch";
    hold.note = 24;
    hold.down = true;
    source.instrumentControlEvents.push_back(hold);
    auto release = control(8, "release");
    release.type = "keySwitch";
    release.note = 24;
    source.instrumentControlEvents.push_back(release);
    auto latch = control(1, "latch");
    latch.type = "keySwitch";
    latch.note = 26;
    latch.latch = true;
    latch.down = true;
    source.instrumentControlEvents.push_back(latch);
    auto first = control(2, "first");
    first.type = "controlChange";
    first.controllerNumber = 11;
    first.controllerValue = 96;
    source.instrumentControlEvents.push_back(first);
    auto second = control(4, "second");
    second.type = "controlChange";
    second.controllerNumber = 11;
    second.controllerValue = 40;
    source.instrumentControlEvents.push_back(second);

    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, {}, TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}},
                                       10.0, compiled, error))
        << error.toStdString();
    juce::MidiBuffer buffer;
    schedule({compiled}, 5, 1, buffer, true);
    std::vector<juce::MidiMessage> messages;
    for (const auto metadata : buffer) messages.push_back(metadata.getMessage());
    ASSERT_EQ(messages.size(), 4u);
    EXPECT_TRUE(messages[0].isNoteOn() && messages[0].getNoteNumber() == 24);
    EXPECT_TRUE(messages[1].isNoteOn() && messages[1].getNoteNumber() == 26);
    EXPECT_TRUE(messages[2].isNoteOff() && messages[2].getNoteNumber() == 26);
    EXPECT_TRUE(messages[3].isController() && messages[3].getControllerNumber() == 11 &&
                messages[3].getControllerValue() == 40);

    juce::MidiBuffer resumed;
    schedule({compiled}, 5, 1, resumed, false);
    EXPECT_EQ(resumed.getNumEvents(), 0);

    juce::MidiBuffer afterEnd;
    schedule({compiled}, 16, 1, afterEnd, true);
    std::vector<juce::MidiMessage> afterEndMessages;
    for (const auto metadata : afterEnd) afterEndMessages.push_back(metadata.getMessage());
    EXPECT_FALSE(
        std::any_of(afterEndMessages.begin(), afterEndMessages.end(), [](const auto& message) {
            return message.isNoteOnOrOff() && message.getNoteNumber() == 24;
        }));
}

TEST(MidiSchedulerTest, RestoresMidiControlsByAbsoluteTimeAcrossOverlappingClips) {
    const TimelineTimebase timebase{10, {{0, 60.0}}, {{0, 4, 4}}};
    const auto compile = [&](const std::uint64_t start, MidiClipSpec source) {
        MidiCompileOptions options;
        options.startTick = start;
        CompiledMidiClip compiled;
        juce::String error;
        EXPECT_TRUE(MidiScheduler::compile(source, options, timebase, 10.0, compiled, error))
            << error.toStdString();
        return compiled;
    };
    const auto control = [](const std::uint64_t tick, const char* id) {
        InstrumentControlEventSpec event;
        event.id = id;
        event.tick = tick;
        return event;
    };

    MidiClipSpec later;
    later.durationTicks = 20;
    auto laterCc = control(0, "later-cc");
    laterCc.type = "controlChange";
    laterCc.controllerNumber = 11;
    laterCc.controllerValue = 30;
    later.instrumentControlEvents.push_back(laterCc);
    auto laterRelease = control(0, "later-release");
    laterRelease.type = "keySwitch";
    laterRelease.note = 24;
    laterRelease.down = false;
    later.instrumentControlEvents.push_back(laterRelease);
    auto laterLatch = control(5, "later-latch");
    laterLatch.type = "keySwitch";
    laterLatch.note = 26;
    laterLatch.latch = true;
    laterLatch.down = true;
    later.instrumentControlEvents.push_back(laterLatch);

    MidiClipSpec earlier;
    earlier.durationTicks = 40;
    auto earlierCc = control(0, "earlier-cc");
    earlierCc.type = "controlChange";
    earlierCc.controllerNumber = 11;
    earlierCc.controllerValue = 70;
    earlier.instrumentControlEvents.push_back(earlierCc);
    auto earlierHold = control(0, "earlier-hold");
    earlierHold.type = "keySwitch";
    earlierHold.note = 24;
    earlierHold.down = true;
    earlier.instrumentControlEvents.push_back(earlierHold);
    auto earlierLatch = control(0, "earlier-latch");
    earlierLatch.type = "keySwitch";
    earlierLatch.note = 25;
    earlierLatch.latch = true;
    earlierLatch.down = true;
    earlier.instrumentControlEvents.push_back(earlierLatch);

    MidiClipSpec sameTickDown;
    sameTickDown.durationTicks = 40;
    auto down = control(0, "same-tick-down");
    down.type = "keySwitch";
    down.note = 30;
    down.down = true;
    sameTickDown.instrumentControlEvents.push_back(down);

    MidiClipSpec sameTickUp;
    sameTickUp.durationTicks = 40;
    auto up = control(0, "same-tick-up");
    up.type = "keySwitch";
    up.note = 30;
    up.down = false;
    sameTickUp.instrumentControlEvents.push_back(up);

    const auto laterClip = compile(90, later);
    const auto earlierClip = compile(60, earlier);
    const auto downClip = compile(60, sameTickDown);
    const auto upClip = compile(60, sameTickUp);

    juce::MidiBuffer buffer;
    schedule({laterClip, earlierClip, downClip, upClip}, 100, 1, buffer, true);
    std::vector<juce::MidiMessage> messages;
    for (const auto metadata : buffer) messages.push_back(metadata.getMessage());
    EXPECT_TRUE(std::any_of(messages.begin(), messages.end(), [](const auto& message) {
        return message.isController() && message.getControllerNumber() == 11 &&
               message.getControllerValue() == 30;
    }));
    EXPECT_TRUE(std::any_of(messages.begin(), messages.end(), [](const auto& message) {
        return message.isNoteOn() && message.getNoteNumber() == 30;
    }));
    EXPECT_TRUE(std::any_of(messages.begin(), messages.end(), [](const auto& message) {
        return message.isNoteOn() && message.getNoteNumber() == 26;
    }));
    EXPECT_FALSE(std::any_of(messages.begin(), messages.end(), [](const auto& message) {
        return message.isNoteOnOrOff() && message.getNoteNumber() == 24;
    }));
    EXPECT_FALSE(std::any_of(messages.begin(), messages.end(), [](const auto& message) {
        return message.isNoteOn() && message.getNoteNumber() == 25;
    }));
}

TEST(MidiSchedulerTest, OrdersMidiControlsAcrossOverlappingClipsByAbsoluteTime) {
    const TimelineTimebase timebase{10, {{0, 60.0}}, {{0, 4, 4}}};
    const auto compile = [&](const std::uint64_t start, const std::uint64_t duration,
                             MidiClipSpec source) {
        MidiCompileOptions options;
        options.startTick = start;
        source.durationTicks = duration;
        CompiledMidiClip compiled;
        juce::String error;
        EXPECT_TRUE(MidiScheduler::compile(source, options, timebase, 10.0, compiled, error))
            << error.toStdString();
        return compiled;
    };
    const auto control = [](const std::uint64_t tick, const char* id,
                            const std::uint32_t sourceOrder) {
        InstrumentControlEventSpec event;
        event.id = id;
        event.tick = tick;
        event.sourceOrder = sourceOrder;
        return event;
    };

    MidiClipSpec earlier;
    auto reset = control(10, "reset", 0);
    reset.type = "controlChange";
    reset.controllerNumber = 68;
    reset.controllerValue = 0;
    earlier.instrumentControlEvents.push_back(reset);
    auto release = control(10, "release", 0);
    release.type = "keySwitch";
    release.note = 24;
    release.down = false;
    earlier.instrumentControlEvents.push_back(release);

    MidiClipSpec later;
    auto value = control(20, "value", 1);
    value.type = "controlChange";
    value.controllerNumber = 68;
    value.controllerValue = 64;
    later.instrumentControlEvents.push_back(value);
    auto press = control(20, "press", 2);
    press.type = "keySwitch";
    press.note = 24;
    press.down = true;
    later.instrumentControlEvents.push_back(press);
    later.notes.push_back({20, 10, 60, 100, 1});

    const auto earlierClip = compile(100, 20, earlier);
    const auto laterClip = compile(90, 40, later);

    const auto messagesFor = [&](const std::vector<CompiledMidiClip>& clips) {
        juce::MidiBuffer buffer;
        schedule(clips, 110, 1, buffer);
        std::vector<juce::MidiMessage> messages;
        for (const auto metadata : buffer) messages.push_back(metadata.getMessage());
        return messages;
    };
    const auto forward = messagesFor({earlierClip, laterClip});
    ASSERT_EQ(forward.size(), 5u);
    EXPECT_TRUE(forward[0].isNoteOff() && forward[0].getNoteNumber() == 24);
    EXPECT_TRUE(forward[1].isController() && forward[1].getControllerNumber() == 68 &&
                forward[1].getControllerValue() == 0);
    EXPECT_TRUE(forward[2].isController() && forward[2].getControllerNumber() == 68 &&
                forward[2].getControllerValue() == 64);
    EXPECT_TRUE(forward[3].isNoteOn() && forward[3].getNoteNumber() == 24);
    EXPECT_TRUE(forward[4].isNoteOn() && forward[4].getNoteNumber() == 60);

    const auto reversed = messagesFor({laterClip, earlierClip});
    ASSERT_EQ(reversed.size(), 5u);
    EXPECT_TRUE(reversed[0].isNoteOff() && reversed[0].getNoteNumber() == 24);
    EXPECT_TRUE(reversed[1].isController() && reversed[1].getControllerNumber() == 68 &&
                reversed[1].getControllerValue() == 64);
    EXPECT_TRUE(reversed[2].isNoteOn() && reversed[2].getNoteNumber() == 24);
    EXPECT_TRUE(reversed[3].isController() && reversed[3].getControllerNumber() == 68 &&
                reversed[3].getControllerValue() == 0);
    EXPECT_TRUE(reversed[4].isNoteOn() && reversed[4].getNoteNumber() == 60);

    juce::MidiBuffer restored;
    schedule({laterClip, earlierClip}, 111, 1, restored, true);
    std::vector<juce::MidiMessage> restoredMessages;
    for (const auto metadata : restored) restoredMessages.push_back(metadata.getMessage());
    EXPECT_TRUE(std::any_of(
        restoredMessages.begin(), restoredMessages.end(),
        [](const auto& message) { return message.isNoteOn() && message.getNoteNumber() == 24; }));
    EXPECT_TRUE(
        std::any_of(restoredMessages.begin(), restoredMessages.end(), [](const auto& message) {
            return message.isController() && message.getControllerNumber() == 68 &&
                   message.getControllerValue() == 0;
        }));
    EXPECT_FALSE(std::any_of(
        restoredMessages.begin(), restoredMessages.end(),
        [](const auto& message) { return message.isNoteOff() && message.getNoteNumber() == 24; }));

    MidiClipSpec firstExact;
    auto firstExactValue = control(0, "first-exact", 0);
    firstExactValue.type = "controlChange";
    firstExactValue.controllerNumber = 68;
    firstExactValue.controllerValue = 12;
    firstExact.instrumentControlEvents.push_back(firstExactValue);

    MidiClipSpec secondExact;
    auto secondExactValue = control(0, "second-exact", 0);
    secondExactValue.type = "controlChange";
    secondExactValue.controllerNumber = 68;
    secondExactValue.controllerValue = 34;
    secondExact.instrumentControlEvents.push_back(secondExactValue);

    const auto firstExactClip = compile(110, 20, firstExact);
    const auto secondExactClip = compile(110, 20, secondExact);
    const auto forwardExact = messagesFor({firstExactClip, secondExactClip});
    const auto reversedExact = messagesFor({secondExactClip, firstExactClip});
    ASSERT_EQ(forwardExact.size(), 2u);
    ASSERT_EQ(reversedExact.size(), 2u);
    EXPECT_EQ(forwardExact[0].getControllerValue(), 12);
    EXPECT_EQ(forwardExact[1].getControllerValue(), 34);
    EXPECT_EQ(reversedExact[0].getControllerValue(), 34);
    EXPECT_EQ(reversedExact[1].getControllerValue(), 12);

    juce::MidiBuffer restoredExact;
    schedule({secondExactClip, firstExactClip}, 111, 1, restoredExact, true);
    std::vector<juce::MidiMessage> restoredExactMessages;
    for (const auto metadata : restoredExact)
        restoredExactMessages.push_back(metadata.getMessage());
    ASSERT_EQ(restoredExactMessages.size(), 1u);
    EXPECT_TRUE(restoredExactMessages[0].isController());
    EXPECT_EQ(restoredExactMessages[0].getControllerNumber(), 68);
    EXPECT_EQ(restoredExactMessages[0].getControllerValue(), 12);
}

TEST(MidiSchedulerTest, RestoresLoopControlStateFromThePreviousIteration) {
    MidiClipSpec source;
    source.durationTicks = 4;
    const auto control = [](const std::uint64_t tick, const char* id) {
        InstrumentControlEventSpec event;
        event.id = id;
        event.tick = tick;
        return event;
    };
    auto down = control(0, "down");
    down.type = "keySwitch";
    down.note = 24;
    down.down = true;
    source.instrumentControlEvents.push_back(down);
    auto up = control(2, "up");
    up.type = "keySwitch";
    up.note = 24;
    source.instrumentControlEvents.push_back(up);
    auto first = control(1, "first");
    first.type = "controlChange";
    first.controllerNumber = 7;
    first.controllerValue = 10;
    source.instrumentControlEvents.push_back(first);
    auto last = control(3, "last");
    last.type = "controlChange";
    last.controllerNumber = 7;
    last.controllerValue = 20;
    source.instrumentControlEvents.push_back(last);
    auto initial = control(0, "initial");
    initial.type = "controlChange";
    initial.controllerNumber = 11;
    initial.controllerValue = 96;
    source.instrumentControlEvents.push_back(initial);
    auto reset = control(4, "reset");
    reset.type = "controlChange";
    reset.controllerNumber = 11;
    reset.controllerValue = 0;
    source.instrumentControlEvents.push_back(reset);

    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, {.loop = true},
                                       TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}}, 10.0,
                                       compiled, error))
        << error.toStdString();
    juce::MidiBuffer buffer;
    schedule({compiled}, 6, 1, buffer, true);
    std::vector<juce::MidiMessage> messages;
    for (const auto metadata : buffer) messages.push_back(metadata.getMessage());
    ASSERT_EQ(messages.size(), 4u);
    EXPECT_TRUE(messages[0].isNoteOn() && messages[0].getNoteNumber() == 24);
    EXPECT_TRUE(messages[1].isController() && messages[1].getControllerNumber() == 7 &&
                messages[1].getControllerValue() == 10);
    EXPECT_TRUE(messages[2].isController() && messages[2].getControllerNumber() == 11 &&
                messages[2].getControllerValue() == 96);
    EXPECT_TRUE(messages[3].isNoteOff() && messages[3].getNoteNumber() == 24);

    juce::MidiBuffer boundary;
    schedule({compiled}, 4, 1, boundary, false);
    std::vector<int> boundaryValues;
    for (const auto metadata : boundary) {
        const auto message = metadata.getMessage();
        if (message.isController() && message.getControllerNumber() == 11)
            boundaryValues.push_back(message.getControllerValue());
    }
    EXPECT_EQ(boundaryValues, (std::vector<int>{0, 96}));

    juce::MidiBuffer afterBoundary;
    schedule({compiled}, 5, 1, afterBoundary, true);
    std::vector<juce::MidiMessage> afterBoundaryMessages;
    for (const auto metadata : afterBoundary)
        afterBoundaryMessages.push_back(metadata.getMessage());
    const auto boundaryController = std::find_if(
        afterBoundaryMessages.begin(), afterBoundaryMessages.end(), [](const auto& message) {
            return message.isController() && message.getControllerNumber() == 11;
        });
    ASSERT_NE(boundaryController, afterBoundaryMessages.end());
    EXPECT_EQ(boundaryController->getControllerValue(), 96);

    juce::MidiBuffer early;
    schedule({compiled}, 2, 1, early, true);
    std::vector<juce::MidiMessage> earlyMessages;
    for (const auto metadata : early) earlyMessages.push_back(metadata.getMessage());
    const auto earlyController =
        std::find_if(earlyMessages.begin(), earlyMessages.end(), [](const auto& message) {
            return message.isController() && message.getControllerNumber() == 7;
        });
    ASSERT_NE(earlyController, earlyMessages.end());
    EXPECT_EQ(earlyController->getControllerValue(), 10);
}

TEST(MidiSchedulerTest, CompilesVst3PerformanceControlsBeforeSameTickNotes) {
    MidiClipSpec source;
    source.durationTicks = 4;
    source.notes.push_back({0, 4, 60, 100, 1});
    const auto control = [](const std::uint64_t tick, const char* id, const char* type) {
        InstrumentControlEventSpec event;
        event.id = id;
        event.tick = tick;
        event.type = type;
        return event;
    };
    auto sustain = control(0, "sustain", "sustainPedal");
    sustain.down = true;
    source.instrumentControlEvents.push_back(sustain);
    auto mod = control(0, "mod", "modWheel");
    mod.value = 0.5f;
    source.instrumentControlEvents.push_back(mod);
    auto pitchCenter = control(0, "pitch-center", "pitchBend");
    pitchCenter.value = 0.0f;
    source.instrumentControlEvents.push_back(pitchCenter);
    auto pressure = control(0, "pressure", "aftertouch");
    pressure.value = 1.0f;
    source.instrumentControlEvents.push_back(pressure);
    auto pitchMax = control(1, "pitch-max", "pitchBend");
    pitchMax.value = 1.0f;
    source.instrumentControlEvents.push_back(pitchMax);
    source.instrumentControlEvents.push_back(control(2, "sustain-up", "sustainPedal"));
    auto pitchMin = control(3, "pitch-min", "pitchBend");
    pitchMin.value = -1.0f;
    source.instrumentControlEvents.push_back(pitchMin);

    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, {}, TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}},
                                       10.0, compiled, error))
        << error.toStdString();
    ASSERT_EQ(compiled.events.size(), 9u);
    const auto& events = compiled.events;
    EXPECT_TRUE(events[0].message.isController() && events[0].message.getChannel() == 1 &&
                events[0].message.getControllerNumber() == 64 &&
                events[0].message.getControllerValue() == 127);
    EXPECT_TRUE(events[1].message.isController() && events[1].message.getChannel() == 1 &&
                events[1].message.getControllerNumber() == 1 &&
                events[1].message.getControllerValue() == 64);
    EXPECT_TRUE(events[2].message.isPitchWheel() && events[2].message.getChannel() == 1 &&
                events[2].message.getPitchWheelValue() == 8192);
    EXPECT_TRUE(events[3].message.isChannelPressure() && events[3].message.getChannel() == 1 &&
                events[3].message.getChannelPressureValue() == 127);
    EXPECT_TRUE(events[4].message.isNoteOn() && events[4].message.getNoteNumber() == 60);
    EXPECT_TRUE(events[5].message.isPitchWheel() &&
                events[5].message.getPitchWheelValue() == 16383);
    EXPECT_TRUE(events[6].message.isController() && events[6].message.getControllerNumber() == 64 &&
                events[6].message.getControllerValue() == 0);
    EXPECT_TRUE(events[7].message.isPitchWheel() && events[7].message.getPitchWheelValue() == 0);
    EXPECT_TRUE(events[8].message.isNoteOff() && events[8].message.getNoteNumber() == 60);
}

TEST(MidiSchedulerTest, SameTickOrderingIsSharedBySonalloyAndVst3) {
    MidiClipSpec source;
    source.durationTicks = 4;
    source.notes = {{0, 2, 60, 100, 1}, {2, 2, 64, 100, 1}};
    InstrumentControlEventSpec pedal;
    pedal.id = "pedal";
    pedal.tick = 2;
    pedal.type = "sustainPedal";
    pedal.down = true;
    source.instrumentControlEvents.push_back(pedal);
    InstrumentControlEventSpec bend;
    bend.id = "bend";
    bend.tick = 2;
    bend.type = "pitchBend";
    bend.value = 0.5f;
    source.instrumentControlEvents.push_back(bend);
    const TimelineTimebase timebase{10, {{0, 60.0}}, {{0, 4, 4}}};

    MidiCompileOptions direct;
    direct.directInstrumentEvents = true;
    CompiledMidiClip sonalloy;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, direct, timebase, 10.0, sonalloy, error))
        << error.toStdString();
    std::array<SonalloyEvent, 4> events{};
    std::array<InstrumentEventOrder, 4> ordering{};
    ASSERT_EQ(MidiScheduler::scheduleInstrumentEvents({sonalloy}, 2, 1, events.data(),
                                                      ordering.data(), events.size()),
              4u);
    EXPECT_EQ(events[0].event_type, SONALLOY_EVENT_NOTE_OFF);
    EXPECT_EQ(events[0].note_number, 60);
    EXPECT_EQ(events[1].event_type, SONALLOY_EVENT_SUSTAIN);
    EXPECT_TRUE(events[1].bool_value != 0);
    EXPECT_EQ(events[2].event_type, SONALLOY_EVENT_PITCH_BEND);
    EXPECT_EQ(events[3].event_type, SONALLOY_EVENT_NOTE_ON);
    EXPECT_EQ(events[3].note_number, 64);

    CompiledMidiClip vst3;
    ASSERT_TRUE(MidiScheduler::compile(source, {}, timebase, 10.0, vst3, error))
        << error.toStdString();
    const auto messages = scheduledMessages(vst3, 2, 1);
    ASSERT_EQ(messages.size(), 4u);
    EXPECT_TRUE(messages[0].isNoteOff() && messages[0].getNoteNumber() == 60);
    EXPECT_TRUE(messages[1].isController() && messages[1].getControllerNumber() == 64 &&
                messages[1].getControllerValue() == 127);
    EXPECT_TRUE(messages[2].isPitchWheel());
    EXPECT_TRUE(messages[3].isNoteOn() && messages[3].getNoteNumber() == 64);
}

TEST(MidiSchedulerTest, OrdersSameSampleEventsByTickBeforeCategoryOnBothPaths) {
    CompiledMidiClip vst3;
    vst3.durationTicks = 100;
    vst3.lengthSamples = 100;
    vst3.events.push_back({5, InstrumentEventCategory::sustainPedal,
                           juce::MidiMessage::controllerEvent(1, 64, 127), 10, 0});
    vst3.events.push_back(
        {5, InstrumentEventCategory::noteOff, juce::MidiMessage::noteOff(1, 60), 11, 1});
    const auto messages = scheduledMessages(vst3, 5, 1);
    ASSERT_EQ(messages.size(), 2u);
    EXPECT_TRUE(messages[0].isController() && messages[0].getControllerNumber() == 64);
    EXPECT_TRUE(messages[1].isNoteOff() && messages[1].getNoteNumber() == 60);

    SonalloyEvent sustain{};
    sustain.event_type = SONALLOY_EVENT_SUSTAIN;
    sustain.bool_value = 1;
    SonalloyEvent off{};
    off.event_type = SONALLOY_EVENT_NOTE_OFF;
    off.note_number = 60;
    CompiledMidiClip sonalloy;
    sonalloy.durationTicks = 100;
    sonalloy.lengthSamples = 100;
    sonalloy.events.push_back({5, InstrumentEventCategory::sustainPedal, {}, 10, 0, sustain, {}});
    sonalloy.events.push_back({5, InstrumentEventCategory::noteOff, {}, 11, 1, off, {}});
    std::array<SonalloyEvent, 2> events{};
    std::array<InstrumentEventOrder, 2> ordering{};
    ASSERT_EQ(MidiScheduler::scheduleInstrumentEvents({sonalloy}, 5, 1, events.data(),
                                                      ordering.data(), events.size()),
              2u);
    EXPECT_EQ(events[0].event_type, SONALLOY_EVENT_SUSTAIN);
    EXPECT_EQ(events[1].event_type, SONALLOY_EVENT_NOTE_OFF);
}

TEST(MidiSchedulerTest, RestoresLatestVst3PerformanceControlsAfterSeekAndLoop) {
    MidiClipSpec source;
    source.durationTicks = 8;
    const auto control = [](const std::uint64_t tick, const char* id, const char* type,
                            const float value) {
        InstrumentControlEventSpec event;
        event.id = id;
        event.tick = tick;
        event.type = type;
        event.value = value;
        return event;
    };
    auto sustainDown = control(0, "sustain-down", "sustainPedal", 0.0f);
    sustainDown.down = true;
    source.instrumentControlEvents.push_back(sustainDown);
    source.instrumentControlEvents.push_back(control(1, "mod-early", "modWheel", 0.25f));
    source.instrumentControlEvents.push_back(control(2, "pitch-early", "pitchBend", -0.5f));
    source.instrumentControlEvents.push_back(control(3, "pressure-early", "aftertouch", 0.5f));
    source.instrumentControlEvents.push_back(control(4, "sustain-up", "sustainPedal", 0.0f));
    auto explicitMod = control(4, "mod-explicit", "controlChange", 0.0f);
    explicitMod.controllerNumber = 1;
    explicitMod.controllerValue = 10;
    source.instrumentControlEvents.push_back(explicitMod);
    source.instrumentControlEvents.push_back(control(5, "pitch-late", "pitchBend", 0.5f));
    source.instrumentControlEvents.push_back(control(6, "mod-late", "modWheel", 1.0f));
    source.instrumentControlEvents.push_back(control(7, "pressure-late", "aftertouch", 0.0f));

    const TimelineTimebase timebase{10, {{0, 60.0}}, {{0, 4, 4}}};
    const auto messagesAt = [&](const CompiledMidiClip& clip, const std::int64_t start,
                                const bool restore) {
        juce::MidiBuffer buffer;
        schedule({clip}, start, 1, buffer, restore);
        std::vector<juce::MidiMessage> messages;
        for (const auto metadata : buffer) messages.push_back(metadata.getMessage());
        return messages;
    };

    CompiledMidiClip compiled;
    juce::String error;
    ASSERT_TRUE(MidiScheduler::compile(source, {}, timebase, 10.0, compiled, error))
        << error.toStdString();
    const auto seek = messagesAt(compiled, 8, true);
    ASSERT_EQ(seek.size(), 4u);
    EXPECT_TRUE(seek[0].isController() && seek[0].getControllerNumber() == 1 &&
                seek[0].getControllerValue() == 127);
    EXPECT_TRUE(seek[1].isController() && seek[1].getControllerNumber() == 64 &&
                seek[1].getControllerValue() == 0);
    EXPECT_TRUE(seek[2].isPitchWheel() && seek[2].getPitchWheelValue() == 12287);
    EXPECT_TRUE(seek[3].isChannelPressure() && seek[3].getChannelPressureValue() == 0);

    // Before the first pitchBend / aftertouch / modWheel, seeking restores the
    // neutral values instead of leaving stale plugin state.
    CompiledMidiClip future = compiled;
    future.startSample = 10;
    const auto beforeStart = messagesAt(future, 5, true);
    ASSERT_EQ(beforeStart.size(), 3u);
    EXPECT_TRUE(beforeStart[0].isController() && beforeStart[0].getControllerNumber() == 1 &&
                beforeStart[0].getControllerValue() == 0);
    EXPECT_TRUE(beforeStart[1].isPitchWheel() && beforeStart[1].getPitchWheelValue() == 8192);
    EXPECT_TRUE(beforeStart[2].isChannelPressure() &&
                beforeStart[2].getChannelPressureValue() == 0);

    CompiledMidiClip looped;
    ASSERT_TRUE(MidiScheduler::compile(source, {.loop = true}, timebase, 10.0, looped, error))
        << error.toStdString();
    const auto loopSeek = messagesAt(looped, 11, true);
    // Four restored values, then the aftertouch scheduled at this loop position.
    ASSERT_EQ(loopSeek.size(), 5u);
    EXPECT_TRUE(loopSeek[0].isController() && loopSeek[0].getControllerNumber() == 1 &&
                loopSeek[0].getControllerValue() == 32);
    EXPECT_TRUE(loopSeek[1].isController() && loopSeek[1].getControllerNumber() == 64 &&
                loopSeek[1].getControllerValue() == 127);
    EXPECT_TRUE(loopSeek[2].isPitchWheel() && loopSeek[2].getPitchWheelValue() == 4096);
    EXPECT_TRUE(loopSeek[3].isChannelPressure() && loopSeek[3].getChannelPressureValue() == 0);
    EXPECT_TRUE(loopSeek[4].isChannelPressure() && loopSeek[4].getChannelPressureValue() == 64);
}

TEST(MidiSchedulerTest, RejectsParameterControlsOnVst3Tracks) {
    for (const char* type : {"parameterChange", "parameterRamp"}) {
        MidiClipSpec source;
        source.durationTicks = 4;
        InstrumentControlEventSpec event;
        event.id = "parameter";
        event.type = type;
        event.parameter = "tone";
        event.value = 0.25f;
        event.endValue = 0.75f;
        event.durationTicks = 2;
        source.instrumentControlEvents.push_back(event);

        CompiledMidiClip compiled;
        juce::String error;
        EXPECT_FALSE(MidiScheduler::compile(
            source, {}, TimelineTimebase{10, {{0, 60.0}}, {{0, 4, 4}}}, 10.0, compiled, error))
            << type;
        EXPECT_TRUE(error.contains("Sonalloy")) << error.toStdString() << " (" << type << ")";
    }
}

}  // namespace
}  // namespace riffra
