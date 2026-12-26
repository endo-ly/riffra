#include "MidiScheduler.h"

#include <algorithm>
#include <cmath>
#include <limits>
#include <map>
#include <numeric>
#include <set>
#include <tuple>

namespace riffra {
namespace {

int channel(const int value) noexcept { return juce::jlimit(1, 16, value); }

int midiValue(const double normalized, const int maximum) noexcept {
    return static_cast<int>(std::lround(normalized * maximum));
}

void appendEvent(CompiledMidiClip& destination, const juce::MidiMessage& message,
                 const std::int64_t offset, const InstrumentEventCategory category,
                 const std::uint64_t originalTick) {
    if (offset < 0 || offset > destination.lengthSamples) return;
    destination.events.push_back({offset, category, message, originalTick});
}

// Playback and seek restoration share this order on both the VST3 and the
// built-in instrument paths. Absolute sample comes first, then absolute
// musical tick, then the same-tick category (note-off, sustain pedal, other
// controls, note-on), canonical clip order, loop iteration, source order, and
// compiled order. No controller value or note number decides priority.
using MidiOrderKey = std::tuple<std::int64_t, std::uint64_t, InstrumentEventCategory, std::uint64_t,
                                std::uint64_t, std::uint32_t, std::uint64_t>;

MidiOrderKey midiOrderKey(const MidiEventRef& ref) noexcept {
    return {ref.absoluteSample, ref.absoluteTick,       ref.event->ordering, ref.clipOrder,
            ref.iteration,      ref.event->sourceOrder, ref.eventOrder};
}

std::size_t saturatingAdd(const std::size_t left, const std::size_t right) noexcept {
    if (right > std::numeric_limits<std::size_t>::max() - left)
        return std::numeric_limits<std::size_t>::max();
    return left + right;
}

std::size_t saturatingMultiply(const std::size_t left, const std::size_t right) noexcept {
    if (left != 0 && right > std::numeric_limits<std::size_t>::max() / left)
        return std::numeric_limits<std::size_t>::max();
    return left * right;
}

std::size_t maximumEventsInWindow(std::vector<std::int64_t>& eventSamples,
                                  const int blockSize) noexcept {
    if (eventSamples.empty()) return 0;
    std::sort(eventSamples.begin(), eventSamples.end());
    std::size_t maximum = 0;
    std::size_t firstInWindow = 0;
    for (std::size_t lastInWindow = 0; lastInWindow < eventSamples.size(); ++lastInWindow) {
        while (firstInWindow <= lastInWindow &&
               eventSamples[lastInWindow] - eventSamples[firstInWindow] >= blockSize)
            ++firstInWindow;
        maximum = std::max(maximum, lastInWindow - firstInWindow + 1);
    }
    return maximum;
}

std::size_t maximumLoopEvents(const CompiledMidiClip& clip, const int blockSize) noexcept {
    const auto eventCount = clip.events.size();
    const auto loopLength = clip.lengthSamples;
    const auto blockLength = static_cast<std::int64_t>(blockSize);
    const auto completeLoops = blockLength / loopLength;
    const auto remainder = blockLength % loopLength;

    // Events at a loop endpoint and at the next loop's offset zero share a
    // timestamp. Treat endpoint events as phase zero when evaluating the
    // remainder so the boundary is counted without expanding the timeline.
    std::size_t zeroOffsetCount = 0;
    while (zeroOffsetCount < eventCount && clip.events[zeroOffsetCount].sampleOffset == 0)
        ++zeroOffsetCount;
    std::size_t endpointCount = 0;
    while (endpointCount < eventCount &&
           clip.events[eventCount - endpointCount - 1].sampleOffset == loopLength)
        ++endpointCount;

    const auto phaseAt = [&](const std::size_t index,
                             const std::int64_t loopIndex) noexcept -> std::int64_t {
        std::int64_t phase = 0;
        if (index < zeroOffsetCount) {
            phase = clip.events[index].sampleOffset;
        } else if (index < zeroOffsetCount + endpointCount) {
            phase = 0;
        } else {
            phase =
                clip.events[zeroOffsetCount + index - zeroOffsetCount - endpointCount].sampleOffset;
        }
        return phase + loopIndex * loopLength;
    };

    const auto completeLoopEvents =
        saturatingMultiply(static_cast<std::size_t>(completeLoops), eventCount);
    if (remainder == 0 || completeLoopEvents == std::numeric_limits<std::size_t>::max())
        return completeLoopEvents;

    std::size_t maximumRemainderEvents = 0;
    std::size_t firstInWindow = 0;
    for (std::size_t lastInWindow = 0; lastInWindow < eventCount * 2; ++lastInWindow) {
        const auto lastLoop = static_cast<std::int64_t>(lastInWindow / eventCount);
        const auto lastPhase = phaseAt(lastInWindow % eventCount, lastLoop);
        while (firstInWindow <= lastInWindow) {
            const auto firstLoop = static_cast<std::int64_t>(firstInWindow / eventCount);
            const auto firstPhase = phaseAt(firstInWindow % eventCount, firstLoop);
            if (lastPhase - firstPhase < remainder) break;
            ++firstInWindow;
        }
        maximumRemainderEvents = std::max(maximumRemainderEvents, lastInWindow - firstInWindow + 1);
    }
    return saturatingAdd(completeLoopEvents, maximumRemainderEvents);
}

std::int64_t positiveModulo(const std::int64_t value, const std::int64_t modulus) noexcept {
    const auto remainder = value % modulus;
    return remainder >= 0 ? remainder : remainder + modulus;
}

std::int64_t addModulo(const std::int64_t left, const std::int64_t right,
                       const std::int64_t modulus) noexcept {
    const auto offset = positiveModulo(right, modulus);
    if (offset == 0) return left;
    return left >= modulus - offset ? left - (modulus - offset) : left + offset;
}

std::size_t maximumPeriodicEvents(const std::vector<const CompiledMidiClip*>& clips,
                                  const int blockSize) noexcept {
    constexpr std::size_t kMaximumAnalysisEvents = 1'000'000;
    std::int64_t period = 1;
    for (const auto* clip : clips) {
        if (clip->lengthSamples <= 0 || clip->events.empty()) continue;
        const auto divisor = std::gcd(period, clip->lengthSamples);
        const auto reduced = period / divisor;
        if (reduced > std::numeric_limits<std::int64_t>::max() / clip->lengthSamples)
            return std::numeric_limits<std::size_t>::max();
        period = reduced * clip->lengthSamples;
    }
    if (period > std::numeric_limits<std::int64_t>::max() / 2)
        return std::numeric_limits<std::size_t>::max();

    std::size_t eventCount = 0;
    for (const auto* clip : clips) {
        if (clip->lengthSamples <= 0 || clip->events.empty()) continue;
        const auto repetitions = static_cast<std::size_t>(period / clip->lengthSamples);
        if (repetitions > kMaximumAnalysisEvents ||
            clip->events.size() > kMaximumAnalysisEvents / repetitions ||
            eventCount > kMaximumAnalysisEvents - repetitions * clip->events.size())
            return std::numeric_limits<std::size_t>::max();
        eventCount += repetitions * clip->events.size();
    }
    if (eventCount == 0) return 0;

    std::vector<std::int64_t> phases;
    phases.reserve(eventCount);
    for (const auto* clip : clips) {
        if (clip->lengthSamples <= 0 || clip->events.empty()) continue;
        const auto repetitions = period / clip->lengthSamples;
        const auto clipStart = positiveModulo(clip->startSample, period);
        for (std::int64_t iteration = 0; iteration < repetitions; ++iteration) {
            const auto iterationStart =
                addModulo(clipStart, iteration * clip->lengthSamples, period);
            for (const auto& event : clip->events)
                phases.push_back(addModulo(iterationStart, event.sampleOffset, period));
        }
    }
    std::sort(phases.begin(), phases.end());

    const auto periodLength = period;
    const auto blockLength = static_cast<std::int64_t>(blockSize);
    const auto fullPeriods = blockLength / periodLength;
    const auto remainder = blockLength % periodLength;
    const auto fullPeriodEvents =
        saturatingMultiply(static_cast<std::size_t>(fullPeriods), phases.size());
    if (fullPeriodEvents == std::numeric_limits<std::size_t>::max()) return fullPeriodEvents;
    if (remainder == 0) return fullPeriodEvents;

    std::vector<std::int64_t> repeatedPhases;
    repeatedPhases.reserve(phases.size() * 2);
    repeatedPhases.insert(repeatedPhases.end(), phases.begin(), phases.end());
    for (const auto phase : phases) repeatedPhases.push_back(phase + periodLength);
    const auto remainderMaximum =
        maximumEventsInWindow(repeatedPhases, static_cast<int>(remainder));
    return saturatingAdd(fullPeriodEvents, remainderMaximum);
}

}  // namespace

std::size_t MidiScheduler::maximumEventsPerBlock(const std::vector<CompiledMidiClip>& clips,
                                                 const int blockSize) noexcept {
    if (blockSize <= 0) return 0;
    std::vector<std::int64_t> nonLoopEventSamples;
    std::vector<const CompiledMidiClip*> loopClips;
    for (const auto& clip : clips) {
        if (clip.muted || clip.events.empty() || clip.lengthSamples <= 0) continue;
        if (clip.loop) {
            loopClips.push_back(&clip);
            continue;
        }
        if (clip.events.size() >
            std::numeric_limits<std::size_t>::max() - nonLoopEventSamples.size())
            return std::numeric_limits<std::size_t>::max();
        nonLoopEventSamples.reserve(nonLoopEventSamples.size() + clip.events.size());
        for (const auto& event : clip.events)
            nonLoopEventSamples.push_back(clip.startSample + event.sampleOffset);
    }
    auto loopMaximum = maximumPeriodicEvents(loopClips, blockSize);
    if (loopMaximum == std::numeric_limits<std::size_t>::max()) {
        loopMaximum = 0;
        for (const auto* clip : loopClips) {
            loopMaximum = saturatingAdd(loopMaximum, maximumLoopEvents(*clip, blockSize));
            if (loopMaximum == std::numeric_limits<std::size_t>::max()) return loopMaximum;
        }
    }
    return saturatingAdd(maximumEventsInWindow(nonLoopEventSamples, blockSize), loopMaximum);
}

std::size_t MidiScheduler::maximumRestoredInstrumentControls(
    const std::vector<CompiledMidiClip>& clips) noexcept {
    std::set<juce::String> parameters;
    std::set<std::uint32_t> types;
    for (const auto& clip : clips) {
        if (clip.muted) continue;
        for (const auto& event : clip.events) {
            if (!event.instrumentEvent) continue;
            const auto type = event.instrumentEvent->event_type;
            if (type == SONALLOY_EVENT_PARAMETER_CHANGE || type == SONALLOY_EVENT_PARAMETER_RAMP)
                parameters.insert(event.parameter);
            else if (type != SONALLOY_EVENT_NOTE_ON && type != SONALLOY_EVENT_NOTE_OFF)
                types.insert(type);
        }
    }
    return parameters.size() + types.size();
}

bool MidiScheduler::prepareBuffer(juce::MidiBuffer& buffer,
                                  const std::size_t eventCapacity) noexcept {
    constexpr auto bytesPerEvent = kMaximumMessageBytes + kMidiEventOverhead;
    if (eventCapacity > static_cast<std::size_t>(std::numeric_limits<int>::max()) / bytesPerEvent)
        return false;
    buffer.ensureSize(static_cast<int>(eventCapacity * bytesPerEvent));
    return true;
}

bool MidiScheduler::compile(const MidiClipSpec& source, const MidiCompileOptions& options,
                            const TimelineTimebase& timebase, const double sampleRate,
                            CompiledMidiClip& destination, juce::String& error,
                            const MidiNoteTransform* const transform) {
    destination = {};
    destination.startTick = options.startTick;
    destination.durationTicks = source.durationTicks;
    destination.startSample = timebase.tickToSample(options.startTick, sampleRate);
    if (options.startTick > std::numeric_limits<std::uint64_t>::max() - source.durationTicks) {
        error = "Timeline MIDI clip end overflows the tick counter.";
        return false;
    }
    destination.lengthSamples = std::max<std::int64_t>(
        1, timebase.tickToSample(options.startTick + source.durationTicks, sampleRate) -
               destination.startSample);
    destination.loop = options.loop;
    destination.muted = source.muted;
    std::uint64_t noteId = options.noteIdBase;
    std::uint32_t noteOrder = 0;
    for (const auto& note : source.notes) {
        if (note.durationTicks == 0 || note.startTick >= source.durationTicks || note.note > 127) {
            error = "Timeline MIDI note has an invalid musical range.";
            return false;
        }
        const auto currentNoteId = noteId++;
        const auto outputNote =
            transform != nullptr
                ? transform->outputNote(static_cast<std::uint8_t>(note.note))
                : std::optional<std::uint8_t>(static_cast<std::uint8_t>(note.note));
        if (!outputNote) continue;
        const auto noteStart = std::min<std::int64_t>(
            destination.lengthSamples - 1,
            std::max<std::int64_t>(
                0, timebase.tickToSample(options.startTick + note.startTick, sampleRate) -
                       destination.startSample));
        const auto noteEnd = std::min<std::int64_t>(
            destination.lengthSamples,
            std::max<std::int64_t>(
                noteStart + 1,
                timebase.tickToSample(
                    options.startTick + note.startTick +
                        std::min(note.durationTicks, source.durationTicks - note.startTick),
                    sampleRate) -
                    destination.startSample));
        if (options.directInstrumentEvents) {
            SonalloyEvent on{};
            on.event_type = SONALLOY_EVENT_NOTE_ON;
            on.note_id = currentNoteId;
            on.note_number = *outputNote;
            on.velocity = static_cast<std::uint8_t>(note.velocity);
            SonalloyEvent off{};
            off.event_type = SONALLOY_EVENT_NOTE_OFF;
            off.note_id = on.note_id;
            off.note_number = on.note_number;
            destination.events.push_back({noteStart,
                                          InstrumentEventCategory::noteOn,
                                          {},
                                          note.startTick,
                                          noteOrder,
                                          on,
                                          {}});
            destination.events.push_back({noteEnd,
                                          InstrumentEventCategory::noteOff,
                                          {},
                                          note.startTick + note.durationTicks,
                                          noteOrder++,
                                          off,
                                          {}});
        } else {
            appendEvent(destination,
                        juce::MidiMessage::noteOn(channel(note.channel), *outputNote,
                                                  static_cast<juce::uint8>(juce::jlimit(
                                                      1, 127, static_cast<int>(note.velocity)))),
                        noteStart, InstrumentEventCategory::noteOn, note.startTick);
            appendEvent(destination, juce::MidiMessage::noteOff(channel(note.channel), *outputNote),
                        noteEnd, InstrumentEventCategory::noteOff,
                        note.startTick + note.durationTicks);
        }
    }
    for (const auto& event : source.events) {
        if (event.tick >= source.durationTicks ||
            (event.kind != MidiEventKindSpec::controlChange &&
             event.kind != MidiEventKindSpec::pitchBend &&
             event.kind != MidiEventKindSpec::channelPressure)) {
            error = "Timeline MIDI event has an invalid type or musical position.";
            return false;
        }
        const auto offset = std::min<std::int64_t>(
            destination.lengthSamples - 1,
            std::max<std::int64_t>(
                0, timebase.tickToSample(options.startTick + event.tick, sampleRate) -
                       destination.startSample));
        const auto eventChannel = channel(event.channel);
        if (event.kind == MidiEventKindSpec::controlChange)
            appendEvent(destination,
                        juce::MidiMessage::controllerEvent(eventChannel, event.data1, event.data2),
                        offset,
                        event.data1 == 64 ? InstrumentEventCategory::sustainPedal
                                          : InstrumentEventCategory::control,
                        event.tick);
        else if (event.kind == MidiEventKindSpec::pitchBend)
            appendEvent(
                destination,
                juce::MidiMessage::pitchWheel(eventChannel, event.data1 | (event.data2 << 7)),
                offset, InstrumentEventCategory::control, event.tick);
        else
            appendEvent(destination,
                        juce::MidiMessage::channelPressureChange(eventChannel, event.data1), offset,
                        InstrumentEventCategory::control, event.tick);
    }
    for (const auto& control : source.instrumentControlEvents) {
        const auto offset = timebase.tickToSample(options.startTick + control.tick, sampleRate) -
                            destination.startSample;
        if (!options.directInstrumentEvents) {
            const auto appendControl = [&](const std::int64_t at, const juce::MidiMessage& message,
                                           const InstrumentEventCategory ordering,
                                           const MidiControlKind kind, const std::uint8_t number,
                                           const std::uint16_t value,
                                           const std::uint64_t originalTick) {
                if (at < 0 || at > destination.lengthSamples) return;
                destination.events.push_back({at,
                                              ordering,
                                              message,
                                              originalTick,
                                              control.sourceOrder,
                                              std::nullopt,
                                              {},
                                              kind,
                                              number,
                                              value});
            };
            if (control.type == "keySwitch") {
                if (control.latch) {
                    // A tick can round to the same sample, so keep the latch pulse audible.
                    const auto pressSample = std::min<std::int64_t>(
                        destination.lengthSamples - 1, std::max<std::int64_t>(0, offset));
                    const auto tick = options.startTick + control.tick;
                    const auto releaseTick =
                        tick < std::numeric_limits<std::uint64_t>::max() ? tick + 1 : tick;
                    const auto releaseOriginalTick =
                        control.tick < std::numeric_limits<std::uint64_t>::max() ? control.tick + 1
                                                                                 : control.tick;
                    const auto releaseSample = std::min<std::int64_t>(
                        destination.lengthSamples,
                        std::max<std::int64_t>(pressSample + 1,
                                               timebase.tickToSample(releaseTick, sampleRate) -
                                                   destination.startSample));
                    appendControl(
                        pressSample,
                        juce::MidiMessage::noteOn(1, control.note, static_cast<juce::uint8>(127)),
                        InstrumentEventCategory::control, MidiControlKind::keyswitchLatch,
                        control.note, 0, control.tick);
                    appendControl(releaseSample, juce::MidiMessage::noteOff(1, control.note),
                                  InstrumentEventCategory::noteOff, MidiControlKind::keyswitchLatch,
                                  control.note, 0, releaseOriginalTick);
                } else if (control.down) {
                    appendControl(
                        offset,
                        juce::MidiMessage::noteOn(1, control.note, static_cast<juce::uint8>(127)),
                        InstrumentEventCategory::control, MidiControlKind::keyswitchHold,
                        control.note, 0, control.tick);
                } else {
                    appendControl(offset, juce::MidiMessage::noteOff(1, control.note),
                                  InstrumentEventCategory::noteOff, MidiControlKind::keyswitchHold,
                                  control.note, 0, control.tick);
                }
                continue;
            }
            if (control.type == "controlChange") {
                appendControl(offset,
                              juce::MidiMessage::controllerEvent(1, control.controllerNumber,
                                                                 control.controllerValue),
                              control.controllerNumber == 64 ? InstrumentEventCategory::sustainPedal
                                                             : InstrumentEventCategory::control,
                              MidiControlKind::controlChange, control.controllerNumber,
                              control.controllerValue, control.tick);
                continue;
            }
            if (control.type == "sustainPedal") {
                const auto value = static_cast<std::uint16_t>(control.down ? 127 : 0);
                appendControl(offset, juce::MidiMessage::controllerEvent(1, 64, value),
                              InstrumentEventCategory::sustainPedal, MidiControlKind::controlChange,
                              64, value, control.tick);
                continue;
            }
            if (control.type == "modWheel") {
                const auto value = static_cast<std::uint16_t>(midiValue(control.value, 127));
                appendControl(offset, juce::MidiMessage::controllerEvent(1, 1, value),
                              InstrumentEventCategory::control, MidiControlKind::controlChange, 1,
                              value, control.tick);
                continue;
            }
            if (control.type == "pitchBend") {
                const auto value =
                    static_cast<std::uint16_t>(midiValue((control.value + 1.0) * 0.5, 16383));
                appendControl(offset, juce::MidiMessage::pitchWheel(1, value),
                              InstrumentEventCategory::control, MidiControlKind::pitchBend, 0,
                              value, control.tick);
                continue;
            }
            if (control.type == "aftertouch") {
                const auto value = static_cast<std::uint16_t>(midiValue(control.value, 127));
                appendControl(offset, juce::MidiMessage::channelPressureChange(1, value),
                              InstrumentEventCategory::control, MidiControlKind::channelPressure, 0,
                              value, control.tick);
                continue;
            }
            error = "Instrument controls require a Sonalloy instrument.";
            return false;
        }
        SonalloyEvent event{};
        event.value = control.value;
        if (control.type == "sustainPedal") {
            event.event_type = SONALLOY_EVENT_SUSTAIN;
            event.bool_value = control.down ? 1 : 0;
        } else if (control.type == "parameterRamp") {
            event.event_type = SONALLOY_EVENT_PARAMETER_RAMP;
            event.start_value = control.value;
            event.value = control.endValue;
            const auto frames =
                timebase.tickToSample(options.startTick + control.tick + control.durationTicks,
                                      sampleRate) -
                timebase.tickToSample(options.startTick + control.tick, sampleRate);
            if (frames <= 0 ||
                static_cast<std::uint64_t>(frames) > std::numeric_limits<std::uint32_t>::max()) {
                error = "Parameter ramp duration exceeds the instrument frame range.";
                return false;
            }
            event.duration_frames = static_cast<std::uint32_t>(frames);
        } else if (control.type == "parameterChange") {
            event.event_type = SONALLOY_EVENT_PARAMETER_CHANGE;
        } else if (control.type == "pitchBend") {
            event.event_type = SONALLOY_EVENT_PITCH_BEND;
        } else if (control.type == "modWheel") {
            event.event_type = SONALLOY_EVENT_MOD_WHEEL;
        } else if (control.type == "aftertouch") {
            event.event_type = SONALLOY_EVENT_AFTERTOUCH;
        } else {
            error = "Unknown instrument control event.";
            return false;
        }
        destination.events.push_back({offset,
                                      instrumentEventCategory(event),
                                      {},
                                      control.tick,
                                      control.sourceOrder,
                                      event,
                                      control.parameter});
    }
    std::stable_sort(destination.events.begin(), destination.events.end(),
                     [](const auto& left, const auto& right) {
                         if (left.sampleOffset != right.sampleOffset)
                             return left.sampleOffset < right.sampleOffset;
                         if (left.originalTick != right.originalTick)
                             return left.originalTick < right.originalTick;
                         if (left.ordering != right.ordering) return left.ordering < right.ordering;
                         return left.sourceOrder < right.sourceOrder;
                     });
    return true;
}

void MidiScheduler::schedule(const std::vector<CompiledMidiClip>& clips,
                             const std::int64_t rangeStart, const int sampleCount,
                             juce::MidiBuffer& destination, std::vector<MidiEventRef>& eventRefs,
                             const bool restoreControls) noexcept {
    eventRefs.clear();
    if (sampleCount <= 0) return;
    if (restoreControls) {
        struct ControlState final {
            bool has = false;
            MidiOrderKey order{};
            bool down = false;
            int value = -1;
        };
        std::array<ControlState, 128> holds;
        std::array<ControlState, 128> latches;
        std::array<ControlState, 128> controllers;
        ControlState pitchBend;
        ControlState channelPressure;
        // When any clip on the track uses a performance control, restore its
        // latest value or the neutral value when none precedes the seek
        // (including before the clip starts), so stale state cannot survive a rewind.
        bool usesPitchBend = false;
        bool usesChannelPressure = false;
        bool usesModWheel = false;
        for (const auto& clip : clips) {
            if (clip.muted || clip.lengthSamples <= 0) continue;
            for (const auto& event : clip.events) {
                if (event.controlKind == MidiControlKind::pitchBend)
                    usesPitchBend = true;
                else if (event.controlKind == MidiControlKind::channelPressure)
                    usesChannelPressure = true;
                else if (event.controlKind == MidiControlKind::controlChange &&
                         event.controlNumber == 1)
                    usesModWheel = true;
            }
        }
        const auto consider = [&](const MidiEventRef& ref) {
            const auto& event = *ref.event;
            ControlState* state = nullptr;
            bool down = false;
            int value = -1;
            if (event.controlKind == MidiControlKind::keyswitchHold) {
                state = &holds[static_cast<std::size_t>(event.controlNumber)];
                down = event.message.isNoteOn();
            } else if (event.controlKind == MidiControlKind::keyswitchLatch) {
                if (!event.message.isNoteOn()) return;
                state = &latches[static_cast<std::size_t>(event.controlNumber)];
                down = true;
            } else if (event.controlKind == MidiControlKind::controlChange) {
                state = &controllers[static_cast<std::size_t>(event.controlNumber)];
                value = static_cast<int>(event.controlValue);
            } else if (event.controlKind == MidiControlKind::pitchBend) {
                state = &pitchBend;
                value = static_cast<int>(event.controlValue);
            } else if (event.controlKind == MidiControlKind::channelPressure) {
                state = &channelPressure;
                value = static_cast<int>(event.controlValue);
            } else {
                return;
            }
            const auto order = midiOrderKey(ref);
            if (state->has && order < state->order) return;
            state->has = true;
            state->order = order;
            state->down = down;
            state->value = value;
        };
        const auto considerClip = [&](const CompiledMidiClip& clip, const std::size_t clipOrder) {
            if (clip.muted || clip.lengthSamples <= 0 || rangeStart <= clip.startSample) return;
            const auto elapsed = rangeStart - clip.startSample;
            const auto iteration = elapsed / clip.lengthSamples;
            const auto phase = elapsed % clip.lengthSamples;
            const auto seek = [&](const std::int64_t currentIteration, const bool prefix) {
                const auto start = clip.startSample + currentIteration * clip.lengthSamples;
                for (std::size_t eventOrder = 0; eventOrder < clip.events.size(); ++eventOrder) {
                    const auto& event = clip.events[eventOrder];
                    if (prefix && event.sampleOffset >= phase) break;
                    const auto absoluteSample = start + event.sampleOffset;
                    if (absoluteSample >= rangeStart) break;
                    const auto absoluteTick =
                        clip.startTick +
                        static_cast<std::uint64_t>(currentIteration) * clip.durationTicks +
                        event.originalTick;
                    consider({&event, absoluteSample, absoluteTick,
                              static_cast<std::uint64_t>(clipOrder),
                              static_cast<std::uint64_t>(currentIteration),
                              static_cast<std::uint64_t>(eventOrder)});
                }
            };
            if (clip.loop) {
                if (iteration > 0) seek(iteration - 1, false);
                if (phase > 0) seek(iteration, true);
            } else {
                seek(0, false);
            }
        };
        for (std::size_t clipOrder = 0; clipOrder < clips.size(); ++clipOrder)
            considerClip(clips[clipOrder], clipOrder);

        for (std::size_t note = 0; note < holds.size(); ++note)
            if (holds[note].has && holds[note].down)
                destination.addEvent(juce::MidiMessage::noteOn(1, static_cast<int>(note),
                                                               static_cast<juce::uint8>(127)),
                                     0);
        auto latch = -1;
        MidiOrderKey latchOrder{};
        for (std::size_t note = 0; note < latches.size(); ++note) {
            if (!latches[note].has) continue;
            if (latch < 0 || latchOrder < latches[note].order) {
                latch = static_cast<int>(note);
                latchOrder = latches[note].order;
            }
        }
        if (latch >= 0) {
            destination.addEvent(juce::MidiMessage::noteOn(1, latch, static_cast<juce::uint8>(127)),
                                 0);
            destination.addEvent(juce::MidiMessage::noteOff(1, latch), sampleCount > 1 ? 1 : 0);
        }
        for (std::size_t number = 0; number < controllers.size(); ++number) {
            if (controllers[number].has)
                destination.addEvent(juce::MidiMessage::controllerEvent(1, static_cast<int>(number),
                                                                        controllers[number].value),
                                     0);
            else if (number == 1 && usesModWheel)
                destination.addEvent(juce::MidiMessage::controllerEvent(1, 1, 0), 0);
        }
        if (pitchBend.has)
            destination.addEvent(juce::MidiMessage::pitchWheel(1, pitchBend.value), 0);
        else if (usesPitchBend)
            destination.addEvent(juce::MidiMessage::pitchWheel(1, 8192), 0);
        if (channelPressure.has)
            destination.addEvent(juce::MidiMessage::channelPressureChange(1, channelPressure.value),
                                 0);
        else if (usesChannelPressure)
            destination.addEvent(juce::MidiMessage::channelPressureChange(1, 0), 0);
    }
    const auto rangeEnd = rangeStart + sampleCount;
    for (std::size_t clipOrder = 0; clipOrder < clips.size(); ++clipOrder) {
        const auto& clip = clips[clipOrder];
        if (clip.muted || clip.lengthSamples <= 0) continue;
        const auto firstIteration =
            clip.loop && rangeStart > clip.startSample
                ? std::max<std::int64_t>(0,
                                         (rangeStart - clip.startSample) / clip.lengthSamples - 1)
                : 0;
        const auto lastIteration =
            clip.loop ? std::max<std::int64_t>(
                            firstIteration, (rangeEnd - clip.startSample + clip.lengthSamples - 1) /
                                                clip.lengthSamples)
                      : 0;
        for (std::int64_t iteration = firstIteration; iteration <= lastIteration; ++iteration) {
            const auto iterationStart = clip.startSample + iteration * clip.lengthSamples;
            const auto localStart = std::max<std::int64_t>(0, rangeStart - iterationStart);
            const auto localEnd = std::min<std::int64_t>(
                clip.lengthSamples, std::max<std::int64_t>(0, rangeEnd - iterationStart));
            const auto isClipBoundary =
                localStart == clip.lengthSamples && localEnd == clip.lengthSamples;
            if (localEnd < localStart || (localEnd == localStart && !isClipBoundary)) {
                if (!clip.loop) break;
                continue;
            }
            const auto begin =
                std::lower_bound(clip.events.begin(), clip.events.end(), localStart,
                                 [](const CompiledMidiEvent& event, const std::int64_t value) {
                                     return event.sampleOffset < value;
                                 });
            auto eventOrder = static_cast<std::size_t>(begin - clip.events.begin());
            for (auto event = begin; event != clip.events.end(); ++event, ++eventOrder) {
                const auto inRange =
                    event->sampleOffset < localEnd ||
                    (event->sampleOffset == clip.lengthSamples && localEnd == clip.lengthSamples);
                if (!inRange) break;
                const auto absoluteSample = iterationStart + event->sampleOffset;
                const auto absoluteTick =
                    clip.startTick + static_cast<std::uint64_t>(iteration) * clip.durationTicks +
                    event->originalTick;
                const auto offset = static_cast<int>(absoluteSample - rangeStart);
                if (!event->instrumentEvent && offset >= 0 && offset < sampleCount)
                    eventRefs.push_back({&*event, absoluteSample, absoluteTick,
                                         static_cast<std::uint64_t>(clipOrder),
                                         static_cast<std::uint64_t>(iteration),
                                         static_cast<std::uint64_t>(eventOrder)});
            }
            if (!clip.loop) break;
        }
    }
    std::sort(eventRefs.begin(), eventRefs.end(),
              [](const MidiEventRef& left, const MidiEventRef& right) {
                  return midiOrderKey(left) < midiOrderKey(right);
              });
    for (const auto& ref : eventRefs)
        (void)destination.addEvent(ref.event->message,
                                   static_cast<int>(ref.absoluteSample - rangeStart));
}

std::size_t MidiScheduler::scheduleInstrumentEvents(
    const std::vector<CompiledMidiClip>& clips, const std::int64_t rangeStart,
    const int sampleCount, SonalloyEvent* destination, InstrumentEventOrder* ordering,
    const std::size_t capacity, const bool restoreControls) noexcept {
    const auto eventKey = [](const InstrumentEventOrder& order) noexcept {
        return std::tuple(order.absoluteSample, order.tick, order.ordering, order.clipOrder,
                          order.iteration, order.sourceOrder, order.eventOrder);
    };
    std::size_t count = 0;
    if (restoreControls) {
        for (std::size_t clipIndex = 0; clipIndex < clips.size(); ++clipIndex) {
            const auto& clip = clips[clipIndex];
            if (clip.muted || rangeStart <= clip.startSample || clip.lengthSamples <= 0) continue;
            const auto lastIteration =
                clip.loop ? (rangeStart - clip.startSample) / clip.lengthSamples : 0;
            const auto firstIteration = std::max<std::int64_t>(0, lastIteration - 1);
            for (auto iteration = firstIteration; iteration <= lastIteration; ++iteration) {
                const auto start = clip.startSample + iteration * clip.lengthSamples;
                for (std::size_t eventIndex = 0; eventIndex < clip.events.size(); ++eventIndex) {
                    const auto& source = clip.events[eventIndex];
                    if (start + source.sampleOffset >= rangeStart) break;
                    if (!source.instrumentEvent) continue;
                    auto event = *source.instrumentEvent;
                    if (event.event_type == SONALLOY_EVENT_NOTE_ON ||
                        event.event_type == SONALLOY_EVENT_NOTE_OFF)
                        continue;
                    const auto parameter = event.event_type == SONALLOY_EVENT_PARAMETER_CHANGE ||
                                           event.event_type == SONALLOY_EVENT_PARAMETER_RAMP;
                    auto position = count;
                    for (std::size_t index = 0; index < count; ++index) {
                        const auto& previous = destination[index];
                        const auto previousParameter =
                            previous.event_type == SONALLOY_EVENT_PARAMETER_CHANGE ||
                            previous.event_type == SONALLOY_EVENT_PARAMETER_RAMP;
                        if ((parameter && previousParameter &&
                             previous.parameter_handle == event.parameter_handle) ||
                            (!parameter && previous.event_type == event.event_type)) {
                            position = index;
                            break;
                        }
                    }
                    const InstrumentEventOrder order{
                        clip.startTick +
                            static_cast<std::uint64_t>(iteration) * clip.durationTicks +
                            source.originalTick,
                        source.ordering,
                        static_cast<std::uint64_t>(clipIndex),
                        static_cast<std::uint64_t>(iteration),
                        source.sourceOrder,
                        static_cast<std::uint64_t>(eventIndex),
                        start + source.sampleOffset};
                    if (position < count && eventKey(order) < eventKey(ordering[position]))
                        continue;
                    if (position == capacity) return capacity + 1;
                    if (position == count) ++count;
                    if (event.event_type == SONALLOY_EVENT_PARAMETER_RAMP) {
                        const auto elapsed =
                            static_cast<std::uint64_t>(rangeStart - start - source.sampleOffset);
                        const auto duration = event.duration_frames;
                        if (elapsed >= duration) {
                            event.event_type = SONALLOY_EVENT_PARAMETER_CHANGE;
                        } else {
                            const auto progress = static_cast<float>(static_cast<double>(elapsed) /
                                                                     static_cast<double>(duration));
                            event.start_value += (event.value - event.start_value) * progress;
                            event.duration_frames -= static_cast<std::uint32_t>(elapsed);
                        }
                    }
                    event.sample_offset = 0;
                    destination[position] = event;
                    ordering[position] = order;
                }
            }
        }
    }
    for (std::size_t index = 1; index < count; ++index) {
        const auto event = destination[index];
        const auto order = ordering[index];
        auto position = index;
        while (position > 0 && eventKey(ordering[position - 1]) > eventKey(order)) {
            destination[position] = destination[position - 1];
            ordering[position] = ordering[position - 1];
            --position;
        }
        destination[position] = event;
        ordering[position] = order;
    }
    const auto rangeEnd = rangeStart + sampleCount;
    for (std::size_t clipIndex = 0; clipIndex < clips.size(); ++clipIndex) {
        const auto& clip = clips[clipIndex];
        if (clip.muted || clip.lengthSamples <= 0) continue;
        const auto first = clip.loop && rangeStart > clip.startSample
                               ? std::max<std::int64_t>(
                                     0, (rangeStart - clip.startSample) / clip.lengthSamples - 1)
                               : 0;
        const auto last = clip.loop ? std::max<std::int64_t>(
                                          first, (rangeEnd - clip.startSample) / clip.lengthSamples)
                                    : 0;
        for (auto iteration = first; iteration <= last; ++iteration) {
            const auto start = clip.startSample + iteration * clip.lengthSamples;
            const auto begin =
                std::lower_bound(clip.events.begin(), clip.events.end(), rangeStart - start,
                                 [](const CompiledMidiEvent& event, std::int64_t sample) {
                                     return event.sampleOffset < sample;
                                 });
            for (auto event = begin; event != clip.events.end(); ++event) {
                const auto sample = start + event->sampleOffset;
                if (sample >= rangeEnd) break;
                if (!event->instrumentEvent) continue;
                if (count == capacity) return capacity + 1;
                auto prepared = *event->instrumentEvent;
                prepared.sample_offset = static_cast<std::uint32_t>(sample - rangeStart);
                if (prepared.event_type == SONALLOY_EVENT_NOTE_ON ||
                    prepared.event_type == SONALLOY_EVENT_NOTE_OFF) {
                    constexpr auto maximumId = std::numeric_limits<std::uint64_t>::max() >> 1;
                    if (clip.noteIdStride != 0 &&
                        static_cast<std::uint64_t>(iteration) >
                            (maximumId - prepared.note_id) / clip.noteIdStride)
                        return capacity + 1;
                    prepared.note_id += static_cast<std::uint64_t>(iteration) * clip.noteIdStride;
                }
                const InstrumentEventOrder order{
                    clip.startTick + static_cast<std::uint64_t>(iteration) * clip.durationTicks +
                        event->originalTick,
                    event->ordering,
                    static_cast<std::uint64_t>(clipIndex),
                    static_cast<std::uint64_t>(iteration),
                    event->sourceOrder,
                    static_cast<std::uint64_t>(event - clip.events.begin()),
                    sample};
                const auto key = eventKey(order);
                auto position = count++;
                while (position > 0 && eventKey(ordering[position - 1]) > key) {
                    destination[position] = destination[position - 1];
                    ordering[position] = ordering[position - 1];
                    --position;
                }
                destination[position] = prepared;
                ordering[position] = order;
            }
        }
    }
    return count;
}

}  // namespace riffra
