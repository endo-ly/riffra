#include "AudioStatusBuilder.h"

#include "device/MidiInputService.h"
#include "device/OutputTap.h"
#include "pipeline/AudioRenderPipeline.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

std::vector<MidiDeviceSpec> midiDevices(const juce::Array<juce::MidiDeviceInfo>& devices) {
    std::vector<MidiDeviceSpec> result;
    result.reserve(static_cast<std::size_t>(devices.size()));
    for (const auto& device : devices) result.push_back({device.identifier, device.name});
    return result;
}

void describeChannels(const juce::StringArray& names, const juce::BigInteger& active,
                      const char* fallbackPrefix, std::vector<AudioChannelSpec>& channels,
                      std::vector<std::uint32_t>& activeChannels) {
    for (int physicalIndex = 0; physicalIndex < names.size(); ++physicalIndex) {
        const auto index = static_cast<std::uint32_t>(physicalIndex);
        channels.push_back({index, names[physicalIndex].isNotEmpty()
                                       ? names[physicalIndex]
                                       : fallbackPrefix + juce::String(physicalIndex + 1)});
        if (active[physicalIndex]) activeChannels.push_back(index);
    }
}

TransportStateSpec transportState(const TransportState state) noexcept {
    switch (state) {
        case TransportState::stopped:
            return TransportStateSpec::stopped;
        case TransportState::starting:
            return TransportStateSpec::starting;
        case TransportState::playing:
            return TransportStateSpec::playing;
        case TransportState::paused:
            return TransportStateSpec::paused;
        case TransportState::faulted:
            return TransportStateSpec::faulted;
    }
    return TransportStateSpec::faulted;
}

RecordingPhaseSpec recordingPhase(const RecordingPhase phase) noexcept {
    switch (phase) {
        case RecordingPhase::idle:
            return RecordingPhaseSpec::idle;
        case RecordingPhase::countingIn:
            return RecordingPhaseSpec::countingIn;
        case RecordingPhase::recording:
            return RecordingPhaseSpec::recording;
        case RecordingPhase::stopping:
            return RecordingPhaseSpec::stopping;
    }
    return RecordingPhaseSpec::idle;
}

}  // namespace

AudioStatusSpec AudioStatusBuilder::currentStatus(juce::AudioDeviceManager& manager,
                                                  const AudioRenderPipeline& pipeline,
                                                  const OutputTap& outputTap,
                                                  const MidiMonitor& midi,
                                                  TimelineEngine& timeline) {
    AudioStatusSpec status;
    status.muteReasons = pipeline.getMuteReasons();
    status.deviceSilenced = outputTap.deviceSilenced();
    if (pipeline.isDeviceFaulted()) {
        status.state = AudioStateSpec::faulted;
        status.message =
            "Audio device disconnected; output is muted and any captured take is preserved.";
    } else if (pipeline.hasMuteReason(MuteReason::OutputOverload)) {
        status.state = AudioStateSpec::muted;
        status.message =
            "Output exceeded +18 dBFS or was not a finite number; it stays muted until the "
            "protection is reset.";
    } else if (status.muteReasons != 0) {
        status.state = AudioStateSpec::muted;
        status.message = "Native audio is connected and muted.";
    } else {
        status.state = AudioStateSpec::ready;
        status.message = "Native audio is ready.";
    }

    const auto projectIdentity = timeline.activeProjectMeterIdentity();
    const auto transientMeters = pipeline.peekTransientMeters(projectIdentity.meterEpoch);
    status.inputPeak = transientMeters.inputPeak;
    status.outputPeak = transientMeters.outputPeak;
    status.invalidSamples = pipeline.getInvalidSampleCount();
    status.feedbackSuspected = pipeline.isFeedbackSuspected();
    status.previewing = pipeline.isPreviewing();
    status.instrumentPreviewing = pipeline.isInstrumentPreviewing();
    status.midiInputActive = midi.isActive();
    status.midiMessages = midi.getMessageCount();
    if (const auto lastNote = midi.getLastNote(); lastNote >= 0)
        status.lastMidiNote = static_cast<std::uint8_t>(lastNote);
    status.recording = pipeline.recordingStatus();

    auto& diagnostics = status.diagnostics;
    diagnostics.realtime.callbackCount = pipeline.getCallbackCount();
    diagnostics.realtime.callbackOverruns = pipeline.getCallbackOverruns();
    const auto window = pipeline.getCallbackWindow();
    diagnostics.realtime.window = {1000, window.callbackCount, window.overruns,
                                   window.averageCallbackDurationUs,
                                   window.maximumCallbackDurationUs};
    diagnostics.clippedSamples = pipeline.getClippedSamples();
    const auto timelineStatus = timeline.status();
    diagnostics.graphPublishCount = timelineStatus.frame.graphPublishCount;
    if (const auto& graph = timelineStatus.graph) {
        status.timelineTick = graph->timelineTick;
        diagnostics.liveMidiDrops = graph->liveMidiDrops;
        diagnostics.trackCount = graph->trackCount;
        diagnostics.instrumentRuntimeCount = graph->instrumentRuntimeCount;
        diagnostics.pluginCount = graph->pluginCount;
        diagnostics.maximumLatencySamples = graph->maximumLatencySamples;
        diagnostics.automationWarnings = graph->automationWarnings;
        diagnostics.graphRevision = graph->revision;
        diagnostics.instrumentFaults = graph->instrumentFaults;
        diagnostics.trackLoads = graph->trackLoads;
    }
    status.internalEffectMeters = timeline.internalEffectMeters();
    const auto projectIdentityAfter = timeline.activeProjectMeterIdentity();
    if (projectIdentity.meterEpoch != projectIdentityAfter.meterEpoch ||
        projectIdentity.projectId != projectIdentityAfter.projectId) {
        status.inputPeak = 0.0;
        status.outputPeak = 0.0;
        status.internalEffectMeters.clear();
    }
    for (const auto& meter : pipeline.rig().consumeInternalEffectMeters()) {
        status.internalEffectMeters.push_back({meter.deviceId, static_cast<double>(meter.peakDb),
                                               static_cast<double>(meter.averageDb)});
    }

    status.midiInputs = midiDevices(juce::MidiInput::getAvailableDevices());
    status.midiOutputs = midiDevices(juce::MidiOutput::getAvailableDevices());

    if (auto* device = manager.getCurrentAudioDevice()) {
        juce::AudioDeviceManager::AudioDeviceSetup setup;
        manager.getAudioDeviceSetup(setup);
        status.driver = device->getTypeName();
        status.inputDevice = setup.inputDeviceName;
        status.outputDevice = setup.outputDeviceName;
        status.inputChannel = static_cast<std::uint32_t>(pipeline.getInputChannel());
        describeChannels(device->getInputChannelNames(), device->getActiveInputChannels(), "Input ",
                         status.inputChannels, status.activeInputChannels);
        describeChannels(device->getOutputChannelNames(), device->getActiveOutputChannels(),
                         "Output ", status.outputChannels, status.activeOutputChannels);
        const auto sampleRate = device->getCurrentSampleRate();
        status.sampleRate = sampleRate;
        status.bufferSize = static_cast<std::uint32_t>(device->getCurrentBufferSizeSamples());
        const auto latencySamples =
            device->getInputLatencyInSamples() + device->getOutputLatencyInSamples();
        status.roundTripMs =
            sampleRate > 0.0 ? 1000.0 * static_cast<double>(latencySamples) / sampleRate : 0.0;
    }
    return status;
}

AudioMetersSpec AudioStatusBuilder::currentMeters(const AudioRenderPipeline& pipeline,
                                                  TimelineEngine& timeline) {
    const auto identityBefore = timeline.activeProjectMeterIdentity();
    const auto transientMeters = pipeline.consumeTransientMeters(identityBefore.meterEpoch);
    auto trackMeters = timeline.meterSnapshot();
    auto busMeters = timeline.busMeterSnapshot();
    const auto identityAfter = timeline.activeProjectMeterIdentity();
    const auto identityStable = identityBefore.projectId == identityAfter.projectId &&
                                identityBefore.meterEpoch == identityAfter.meterEpoch;
    const auto stableMeters =
        identityStable ? transientMeters : AudioMetrics::TransientMeterSnapshot{};

    AudioMetersSpec meters;
    if (identityAfter.projectId.isNotEmpty()) meters.projectId = identityAfter.projectId;
    meters.inputPeak = stableMeters.inputPeak;
    meters.outputPeak = stableMeters.outputPeak;
    meters.outputPeakLeft = stableMeters.outputPeakLeft;
    meters.outputPeakRight = stableMeters.outputPeakRight;
    meters.invalidSamples = pipeline.getInvalidSampleCount();
    meters.clippedSamples = pipeline.getClippedSamples();
    meters.muteReasons = pipeline.getMuteReasons();
    meters.feedbackSuspected = pipeline.isFeedbackSuspected();
    meters.previewing = pipeline.isPreviewing();
    meters.instrumentPreviewing = pipeline.isInstrumentPreviewing();
    if (identityStable) {
        meters.trackMeters = std::move(trackMeters);
        meters.busMeters = std::move(busMeters);
    }
    return meters;
}

TransportStatusSpec AudioStatusBuilder::currentTransport(const TimelineEngine& timeline) {
    const auto status = timeline.status();
    const auto& frame = status.frame;
    TransportStatusSpec transport;
    transport.state = transportState(frame.transportState);
    transport.timelineSample = frame.timelineSample;
    transport.audioClockSample = frame.audioClockSample;
    transport.appliedCommandSequence = frame.appliedCommandSequence;
    transport.recordingPhase = recordingPhase(frame.recordingPhase);
    transport.recordingStartTick = frame.recordingStartTick;
    transport.recordingPassOrdinal = frame.recordingPassOrdinal;
    transport.clockGeneration = frame.clockGeneration;
    transport.discontinuity = frame.discontinuity;
    if (const auto& graph = status.graph) {
        transport.revision = graph->revision;
        transport.timelineTick = graph->timelineTick;
        transport.sampleRate = graph->sampleRate;
        transport.armedTrackIds = graph->armedTrackIds;
        transport.instrumentFaults = graph->instrumentFaults;
    }
    return transport;
}

}  // namespace riffra
