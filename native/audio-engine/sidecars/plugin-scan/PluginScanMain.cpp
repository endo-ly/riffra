#include <JuceHeader.h>

#include <cmath>
#include <optional>

#include "EngineModes.h"
#include "contract/SidecarMessages.h"
#include "plugins/BuildingPluginRack.h"
#include "plugins/LivePluginRack.h"
#include "protocol/AudioProtocol.h"
#include "protocol/ProtocolChannel.h"
#include "protocol/SidecarWatchdog.h"

namespace {

constexpr auto kUsage =
    "Usage: riffra-engine --scan <vst3-path>\n"
    "       riffra-engine --validate-load <vst3-path>\n"
    "       riffra-engine --probe-sidechain <vst3-path>\n"
    "       riffra-engine --describe-parameters <vst3-path> <request.json>";

void writeJson(const juce::var& value) {
    riffra::writeProtocolLine(juce::JSON::toString(value, true).toStdString());
}

juce::var makeError(const juce::String& path, const juce::String& message) {
    return riffra::encodePluginScanError({path, message});
}

juce::var makeLoadTestResult(const juce::String& path, const bool success,
                             const juce::String& message, const double durationMs) {
    return riffra::encodePluginLoadTestResult({path, success, message, durationMs});
}

std::optional<juce::String> validateInstanceCreation(const juce::String& path,
                                                     const juce::String& identifier = {}) {
    riffra::PluginLoadRequest request;
    request.path = path;
    request.pluginIdentifier = identifier;
    request.mode = riffra::PluginProcessingMode::realtime;
    juce::String error;
    if (!riffra::BuildingPluginRack::load(request, 44100.0, 512, error).has_value()) return error;
    return std::nullopt;
}

int scan(const juce::String& path) {
    const auto started = juce::Time::getMillisecondCounterHiRes();
    if (!juce::File(path).exists()) {
        writeJson(makeError(path, "VST3 bundle or file does not exist."));
        return 2;
    }

    juce::VST3PluginFormat format;
    juce::OwnedArray<juce::PluginDescription> descriptions;
    format.findAllTypesForFile(descriptions, path);
    if (descriptions.isEmpty()) {
        writeJson(makeError(path, "No VST3 component could be described."));
        return 3;
    }

    riffra::PluginScanResultSpec result;
    result.path = path;
    for (const auto* description : descriptions)
        if (description != nullptr) result.plugins.push_back(*description);
    const auto loadTestStarted = juce::Time::getMillisecondCounterHiRes();
    std::optional<juce::String> loadError;
    for (const auto* description : descriptions) {
        if (description == nullptr) continue;
        loadError = validateInstanceCreation(path, description->createIdentifierString());
        if (loadError.has_value()) break;
    }
    result.loadTestDurationMs = juce::Time::getMillisecondCounterHiRes() - loadTestStarted;
    result.loadTested = !loadError.has_value();
    result.loadTestMessage =
        loadError.value_or("VST3 instance created and initialized successfully.");
    result.scanDurationMs = juce::Time::getMillisecondCounterHiRes() - started;
    writeJson(riffra::encodePluginScanResult(result));
    return 0;
}

int validateLoad(const juce::String& path) {
    const auto started = juce::Time::getMillisecondCounterHiRes();
    if (!juce::File(path).exists()) {
        writeJson(makeLoadTestResult(path, false, "VST3 bundle or file does not exist.", 0.0));
        return 2;
    }

    const auto loadError = validateInstanceCreation(path);
    const auto durationMs = juce::Time::getMillisecondCounterHiRes() - started;
    if (loadError.has_value()) {
        writeJson(makeLoadTestResult(path, false, *loadError, durationMs));
        return 4;
    }

    writeJson(makeLoadTestResult(path, true, "VST3 instance created and initialized successfully.",
                                 durationMs));
    return 0;
}

int probeSidechainCapability(const juce::String& path) {
    if (!juce::File(path).exists()) {
        writeJson(makeError(path, "VST3 bundle or file does not exist."));
        return 2;
    }

    riffra::PluginLoadRequest request;
    request.path = path;
    request.mode = riffra::PluginProcessingMode::realtime;
    juce::String loadError;
    auto building = riffra::BuildingPluginRack::load(request, 44100.0, 512, loadError);
    if (!building.has_value()) {
        writeJson(makeError(path, loadError));
        return 4;
    }
    auto rack = std::move(*building).publish();

    const auto capability = rack->status().sidechain;
    riffra::PluginSidechainCapabilityResultSpec result;
    result.path = path;
    result.sidechain = {capability.available, capability.mono, capability.stereo,
                        static_cast<std::uint32_t>(capability.channels), capability.reason};
    writeJson(riffra::encodePluginSidechainCapability(result));
    return 0;
}

int describeParameters(const juce::String& path, const juce::String& requestPath) {
    juce::var request;
    const auto parsed = juce::JSON::parse(juce::File(requestPath).loadFileAsString(), request);
    if (parsed.failed() || !request.isObject()) {
        writeJson(makeError(path, "Parameter request is not a JSON object."));
        return 2;
    }
    auto* object = request.getDynamicObject();
    const auto values = object->getProperty("parameterValues");
    const auto data = object->getProperty("stateData");
    const auto displays = object->getProperty("displayRequests");
    if (!values.isArray() || (!data.isVoid() && !data.isString()) || !displays.isArray()) {
        writeJson(makeError(path, "Parameter request has invalid state or display requests."));
        return 2;
    }
    riffra::PluginStateData state;
    if (data.isString()) {
        juce::MemoryOutputStream output(state.stateData, true);
        if (!juce::Base64::convertFromBase64(output, data.toString())) {
            writeJson(makeError(path, "Parameter state is not valid Base64."));
            return 2;
        }
        output.flush();
    }
    for (const auto& item : *values.getArray()) {
        if ((!item.isDouble() && !item.isInt() && !item.isInt64()) ||
            !std::isfinite(static_cast<double>(item)) || static_cast<double>(item) < 0.0 ||
            static_cast<double>(item) > 1.0) {
            writeJson(makeError(path, "Parameter state contains an invalid normalized value."));
            return 2;
        }
        state.parameterValues.push_back(static_cast<float>(static_cast<double>(item)));
    }
    riffra::PluginLoadRequest loadRequest;
    loadRequest.path = path;
    loadRequest.mode = riffra::PluginProcessingMode::realtime;
    juce::String error;
    auto building = riffra::BuildingPluginRack::load(loadRequest, 44100.0, 512, error);
    if (!building.has_value()) {
        writeJson(makeError(path, error));
        return 4;
    }
    if (!state.stateData.isEmpty() || !state.parameterValues.empty()) {
        riffra::PluginStateSpec spec;
        spec.parameterValues = state.parameterValues;
        spec.bypassed = state.bypassed;
        std::optional<juce::TemporaryFile> temporary;
        if (!state.stateData.isEmpty()) {
            temporary.emplace(juce::File::getSpecialLocation(juce::File::tempDirectory)
                                  .getChildFile("riffra-parameter-state-" +
                                                juce::Uuid().toString() + ".vststate"));
            if (!temporary->getFile().replaceWithData(state.stateData.getData(),
                                                      state.stateData.getSize())) {
                writeJson(makeError(path, "Plugin state file could not be written."));
                return 4;
            }
            spec.stateFilePath = temporary->getFile().getFullPathName();
        }
        if (!building->applyPersistedState(spec, error)) {
            writeJson(makeError(path, error));
            return 4;
        }
    }
    auto rack = std::move(*building).publish();
    // Let the plugin process one block so parameters that reconfigure it, such
    // as an effect type selecting its controls, settle before their names, values,
    // and state are read.
    rack->setBypassed(true);
    juce::AudioBuffer<float> scratch(1, 512);
    rack->process(nullptr, 0, nullptr, 0, scratch.getArrayOfWritePointers(), 1, 512);
    rack->setBypassed(false);
    scratch.clear();
    rack->process(nullptr, 0, nullptr, 0, scratch.getArrayOfWritePointers(), 1, 512);
    const auto parameters = rack->parameters();
    const auto captured = rack->captureState(error);
    if (!captured.has_value()) {
        writeJson(makeError(path, error));
        return 4;
    }
    riffra::PluginParametersResultSpec result;
    result.path = path;
    for (const auto& parameter : parameters) {
        riffra::PluginParameterDescriptionSpec entry;
        entry.index = static_cast<std::uint32_t>(parameter.index);
        entry.parameterId = parameter.parameterId;
        entry.name = parameter.name;
        entry.defaultValue = parameter.defaultValue;
        entry.automatable = parameter.automatable;
        entry.discrete = parameter.discrete;
        for (const auto& choice : parameter.choices)
            entry.choices.push_back({choice.value, choice.displayValue});
        result.parameters.push_back(std::move(entry));
    }
    result.parameterValues = captured->parameterValues;
    if (!captured->stateData.isEmpty())
        result.stateData = juce::String(
            juce::Base64::toBase64(captured->stateData.getData(), captured->stateData.getSize()));
    for (const auto& display : *displays.getArray()) {
        auto* query = display.getDynamicObject();
        if (query == nullptr || !query->getProperty("name").isString() ||
            !query->getProperty("display").isString()) {
            writeJson(makeError(path, "Invalid parameter display request."));
            return 2;
        }
        const auto name = query->getProperty("name").toString();
        const auto requestedIndex = query->getProperty("index");
        if (!requestedIndex.isVoid() && !requestedIndex.isInt()) {
            writeJson(makeError(path, "Invalid parameter display index."));
            return 2;
        }
        std::vector<riffra::PluginParameterDisplayConversionSpec> candidates;
        for (const auto& parameter : parameters) {
            const auto matchesIndex =
                requestedIndex.isVoid() || parameter.index == static_cast<int>(requestedIndex);
            if (parameter.name != name || !matchesIndex) continue;
            juce::String conversionError;
            const auto text = query->getProperty("display").toString();
            const auto value =
                rack->resolveParameterDisplay(parameter.index, text, false, conversionError);
            riffra::PluginParameterDisplayConversionSpec candidate;
            candidate.index = static_cast<std::uint32_t>(parameter.index);
            if (value) {
                candidate.value = *value;
            } else {
                candidate.error = conversionError;
            }
            candidates.push_back(std::move(candidate));
        }
        result.conversions.push_back(std::move(candidates));
    }
    writeJson(riffra::encodePluginParameters(result));
    return 0;
}

}  // namespace

namespace riffra {

int runPluginScanMode(const juce::StringArray& arguments, const bool protocolIsolated) {
    if (!protocolIsolated) {
        writeJson(makeError({}, "Could not isolate the protocol channel on standard output."));
        return 1;
    }
    auto options = arguments;
    std::optional<std::uint32_t> parentPid;
    juce::String optionError;
    if (!riffra::extractParentPidOption(options, parentPid, optionError)) {
        writeJson(makeError({}, optionError));
        return 1;
    }
    if (parentPid.has_value()) {
        riffra::exitWhenParentStops(*parentPid);
        riffra::exitWhenRequestPipeCloses();
    }
    juce::ScopedJuceInitialiser_GUI juceInitialiser;
    const auto mode = options[1];
    if (mode == "--describe-parameters" && options.size() == 4)
        return describeParameters(options[2], options[3]);
    if (options.size() != 3) {
        writeJson(makeError({}, kUsage));
        return 1;
    }
    const auto path = options[2];
    if (mode == "--scan") return scan(path);
    if (mode == "--validate-load") return validateLoad(path);
    if (mode == "--probe-sidechain") return probeSidechainCapability(path);
    writeJson(makeError({}, kUsage));
    return 1;
}

}  // namespace riffra
