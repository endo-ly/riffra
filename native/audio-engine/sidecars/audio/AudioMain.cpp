#include <JuceHeader.h>

#include <cstdint>
#include <iostream>
#include <limits>
#include <optional>

#include "app/AudioEngine.h"
#include "device/AudioConfiguration.h"
#include "device/AudioDeviceService.h"
#include "protocol/AudioProtocol.h"
#include "protocol/ProtocolChannel.h"
#include "protocol/SidecarWatchdog.h"

namespace {

using riffra::AudioConfiguration;
using riffra::AudioDeviceService;
using riffra::AudioEngine;

/// Writes the one JSON line produced by a probe invocation.
void writeProbeResult(const juce::var& value) {
    riffra::writeProtocolLine(juce::JSON::toString(value, true).toStdString());
}

/// Rejects invalid process arguments before any protocol output exists.
int rejectArguments(const juce::String& message) {
    std::cerr << message << std::endl;
    return 1;
}

/// Reports a --serve startup failure as a protocol fault.
int failServe(AudioEngine& engine, const juce::String& message) {
    engine.reportEvent(riffra::FaultSpec{{"arguments", message, "sidecar.start", {}}});
    return 1;
}

int runMain(const juce::StringArray& arguments) {
    juce::ScopedJuceInitialiser_GUI juceInitialiser;
    if (arguments.size() < 2) {
        return rejectArguments("Use --probe, --probe-channels or --serve.");
    }
    const auto command = arguments[1];
    auto options = arguments;
    if (command != "--serve") {
        std::optional<std::uint32_t> parentPid;
        juce::String optionError;
        if (!riffra::extractParentPidOption(options, parentPid, optionError)) {
            return rejectArguments(optionError);
        }
        if (parentPid.has_value()) {
            riffra::exitWhenParentStops(*parentPid);
            riffra::exitWhenRequestPipeCloses();
        }
    }
    if (command == "--probe") {
        writeProbeResult(riffra::encodeAudioDeviceProbe(AudioDeviceService::discover()));
        return 0;
    }
    if (command == "--probe-channels") {
        const auto findFlag = [&](const juce::String& flag) -> int {
            return options.indexOf(flag, false, 2);
        };
        const auto secondDriver = findFlag("--audio-driver");
        const auto secondInput = findFlag("--input-device");
        const auto secondOutput = findFlag("--output-device");
        const auto readValue = [&](const int flagIndex) -> juce::String {
            if (flagIndex < 2 || flagIndex + 1 >= options.size()) return {};
            return options[flagIndex + 1];
        };
        const auto driver = readValue(secondDriver);
        const auto inputDevice = readValue(secondInput);
        const auto outputDevice = readValue(secondOutput);
        if (driver.isEmpty()) {
            return rejectArguments("--probe-channels requires --audio-driver.");
        }
        juce::String probeError;
        const auto channels =
            AudioDeviceService::probeDeviceChannels(driver, inputDevice, outputDevice, probeError);
        if (!channels.has_value()) {
            return rejectArguments(probeError);
        }
        writeProbeResult(riffra::encodeDeviceChannels(*channels));
        return 0;
    }
    if (command == "--serve") {
        // The output owner must exist before the first fault can be reported.
        AudioEngine engine;
        if (!riffra::isolateProtocolChannel())
            return failServe(engine, "Could not isolate the protocol channel on standard output.");
        std::optional<std::uint32_t> parentPid;
        AudioConfiguration configuration;
        juce::String crashBreadcrumbPath;
        for (int index = 2; index < arguments.size(); ++index) {
            const auto argument = arguments[index];
            if (argument != "--parent-pid" && argument != "--audio-driver" &&
                argument != "--input-device" && argument != "--input-channel" &&
                argument != "--output-device" && argument != "--sample-rate" &&
                argument != "--buffer-size" && argument != "--crash-breadcrumb")
                continue;
            if (index + 1 >= arguments.size()) {
                return failServe(engine, argument + " requires a value.");
            }
            const auto value = arguments[++index];
            if (argument == "--parent-pid") {
                const auto pid = value.getLargeIntValue();
                if (pid <= 0 || pid > std::numeric_limits<std::uint32_t>::max()) {
                    return failServe(engine, "--parent-pid must be a positive process id.");
                }
                parentPid = static_cast<std::uint32_t>(pid);
            } else if (argument == "--audio-driver") {
                configuration.driver = value;
            } else if (argument == "--input-device") {
                configuration.inputDevice = value;
            } else if (argument == "--input-channel") {
                configuration.inputChannel = value.getIntValue();
                if (configuration.inputChannel < 0) {
                    return failServe(engine, "--input-channel must be zero or greater.");
                }
            } else if (argument == "--output-device") {
                configuration.outputDevice = value;
            } else if (argument == "--sample-rate") {
                configuration.sampleRate = value.getDoubleValue();
            } else if (argument == "--buffer-size") {
                configuration.bufferSize = value.getIntValue();
            } else if (argument == "--crash-breadcrumb") {
                crashBreadcrumbPath = value;
            }
        }
        return engine.serve(parentPid, configuration, crashBreadcrumbPath);
    }
    return rejectArguments("Unknown command: " + command);
}

}  // namespace

#if JUCE_WINDOWS
int wmain(int argc, wchar_t* argv[]) {
    juce::StringArray arguments;
    for (int index = 0; index < argc; ++index) arguments.add(argv[index]);
    return runMain(arguments);
}
#else
int main(int argc, char* argv[]) {
    juce::StringArray arguments;
    for (int index = 0; index < argc; ++index) arguments.add(juce::String::fromUTF8(argv[index]));
    return runMain(arguments);
}
#endif
