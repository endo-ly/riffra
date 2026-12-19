#include "BuildingPluginRack.h"

#include <algorithm>
#include <cmath>
#include <exception>
#include <memory>
#include <string>
#include <utility>

#include "FaultInjection.h"
#include "LivePluginRack.h"

namespace riffra {
namespace {

/// Process-wide VST3 format, registered once and shared by every rack and description scan.
struct SharedPluginFormats final {
    SharedPluginFormats() {
        auto format = std::make_unique<juce::VST3PluginFormat>();
        vst3 = format.get();
        formats.addFormat(std::move(format));
    }

    juce::AudioPluginFormatManager formats;
    juce::VST3PluginFormat* vst3 = nullptr;
};

SharedPluginFormats& sharedPluginFormats() {
    static SharedPluginFormats shared;
    return shared;
}

juce::AudioPluginFormatManager& sharedPluginFormatManager() {
    return sharedPluginFormats().formats;
}

juce::VST3PluginFormat& sharedVst3Format() { return *sharedPluginFormats().vst3; }

bool descriptionMatchesIdentifier(const juce::PluginDescription& description,
                                  const juce::String& identifier) {
    if (description.matchesIdentifierString(identifier)) return true;
    if (!identifier.startsWith(description.pluginFormatName + "-" + description.name + "-"))
        return false;
    const auto endsWithUid = [&identifier](const int uid) {
        return identifier.endsWithIgnoreCase("-" + juce::String::toHexString(uid));
    };
    return endsWithUid(description.uniqueId) || endsWithUid(description.deprecatedUid);
}

struct PluginDescriptionCacheEntry final {
    juce::String path;
    juce::String identifier;
    juce::Time lastModificationTime;
    int64_t fileSize = 0;
    juce::PluginDescription description;
};

juce::File pluginDescriptionCacheFile() {
    return juce::File::getSpecialLocation(juce::File::userApplicationDataDirectory)
        .getChildFile("Riffra")
        .getChildFile("vst3-description-cache.xml");
}

/// Descriptions cached across processes so a cold start only describes new or
/// changed bundles. Entries are keyed by bundle path and component UID, so a
/// multi-component bundle caches every component it publishes.
class PluginDescriptionCache final {
public:
    PluginDescriptionCache()
        : cacheFile(pluginDescriptionCacheFile()), fileLock(cacheFile.getFullPathName() + ".lock") {
        load();
    }

    std::optional<juce::PluginDescription> findOrDescribe(const juce::File& file,
                                                          const juce::String& path,
                                                          const juce::String& identifier) {
        FaultInjection::before(FaultStage::discovery);
        const auto lastModificationTime = file.getLastModificationTime();
        const auto fileSize = file.getSize();
        const auto matches = [&](const PluginDescriptionCacheEntry& entry) {
            return entry.path == path && entry.lastModificationTime == lastModificationTime &&
                   entry.fileSize == fileSize &&
                   (identifier.isEmpty() || entry.identifier == identifier ||
                    descriptionMatchesIdentifier(entry.description, identifier));
        };
        {
            const juce::ScopedLock guard(lock);
            const auto found = std::find_if(entries.begin(), entries.end(), matches);
            if (found != entries.end()) return found->description;
        }

        juce::OwnedArray<juce::PluginDescription> descriptions;
        {
            const juce::ScopedLock guard(vst3ModuleLock());
            sharedVst3Format().findAllTypesForFile(descriptions, path);
        }
        if (descriptions.isEmpty()) return std::nullopt;

        const auto selected = selectPluginComponent(descriptions, identifier);
        {
            const juce::ScopedLock guard(lock);
            entries.erase(std::remove_if(entries.begin(), entries.end(),
                                         [&](const auto& current) { return current.path == path; }),
                          entries.end());
            for (const auto* description : descriptions) {
                if (description == nullptr) continue;
                entries.push_back(PluginDescriptionCacheEntry{
                    path,
                    description->createIdentifierString(),
                    lastModificationTime,
                    fileSize,
                    *description,
                });
            }
            store();
        }
        return selected;
    }

private:
    void load() {
        if (!fileLock.enter(2000)) return;
        const auto xml = juce::XmlDocument::parse(cacheFile);
        if (xml != nullptr) {
            for (auto* element = xml->getFirstChildElement(); element != nullptr;
                 element = element->getNextElement()) {
                if (!element->hasTagName("ENTRY")) continue;
                const auto* description = element->getFirstChildElement();
                PluginDescriptionCacheEntry entry;
                entry.path = element->getStringAttribute("path");
                entry.lastModificationTime = juce::Time(
                    element->getStringAttribute("lastModificationTime").getLargeIntValue());
                entry.fileSize = element->getStringAttribute("fileSize").getLargeIntValue();
                if (description == nullptr || entry.path.isEmpty() ||
                    !entry.description.loadFromXml(*description))
                    continue;
                entry.identifier = element->getStringAttribute("identifier");
                if (entry.identifier.isEmpty())
                    entry.identifier = entry.description.createIdentifierString();
                entries.push_back(std::move(entry));
            }
        }
        fileLock.exit();
    }

    void store() const {
        if (!fileLock.enter(2000)) return;
        juce::XmlElement root("VST3_DESCRIPTION_CACHE");
        for (const auto& entry : entries) {
            auto* element = root.createNewChildElement("ENTRY");
            element->setAttribute("path", entry.path);
            element->setAttribute("identifier", entry.identifier);
            element->setAttribute("lastModificationTime",
                                  juce::String(entry.lastModificationTime.toMilliseconds()));
            element->setAttribute("fileSize", juce::String(entry.fileSize));
            if (auto description = entry.description.createXml())
                element->addChildElement(description.release());
        }
        cacheFile.getParentDirectory().createDirectory();
        const juce::TemporaryFile temporary(cacheFile);
        if (temporary.getFile().replaceWithText(root.toString()))
            temporary.overwriteTargetFileWithTemporary();
        fileLock.exit();
    }

    const juce::File cacheFile;
    mutable juce::InterProcessLock fileLock;
    juce::CriticalSection lock;
    std::vector<PluginDescriptionCacheEntry> entries;
};

PluginDescriptionCache& pluginDescriptionCache() {
    static PluginDescriptionCache cache;
    return cache;
}

}  // namespace

BuildingPluginRack::BuildingPluginRack(std::unique_ptr<LivePluginRack> rack) noexcept
    : live(std::move(rack)) {}

BuildingPluginRack::~BuildingPluginRack() = default;

std::optional<BuildingPluginRack> BuildingPluginRack::load(const PluginLoadRequest& request,
                                                           const double sampleRate,
                                                           const int blockSize,
                                                           juce::String& error) {
    const juce::File file(request.path);
    if (request.path.isEmpty() || !file.exists()) {
        const PluginLoadError failure{
            "pluginPath",
            "VST3 bundle or file does not exist: " + request.path,
        };
        error = failure.scope + ": " + failure.message;
        return std::nullopt;
    }
    ScopedCrashBreadcrumb breadcrumb(
        encodeCrashBreadcrumb(
            {request.deviceId.toStdString(), request.path.toStdString(), {}, "load"}),
        true);
    if (request.observer) request.observer(LoadPhase::creating);
    const auto description =
        pluginDescriptionCache().findOrDescribe(file, request.path, request.pluginIdentifier);
    if (!description.has_value()) {
        const PluginLoadError failure{
            "pluginDescription",
            request.pluginIdentifier.isEmpty()
                ? "No VST3 component could be described: " + request.path
                : "No VST3 component matches identifier " + request.pluginIdentifier + ": " +
                      request.path,
        };
        error = failure.scope + ": " + failure.message;
        return std::nullopt;
    }
    breadcrumb.update(
        encodeCrashBreadcrumb({request.deviceId.toStdString(), request.path.toStdString(),
                               description->name.toStdString(), "load"}));

    juce::String instanceError;
    std::shared_ptr<juce::AudioProcessor> candidate;
    try {
        FaultInjection::before(FaultStage::create);
        {
            const juce::ScopedLock guard(vst3ModuleLock());
            candidate = sharedPluginFormatManager().createPluginInstance(*description, sampleRate,
                                                                         blockSize, instanceError);
        }
    } catch (const std::exception& exception) {
        const PluginLoadError failure{
            "pluginInstance",
            "VST3 instance creation raised an exception: " + juce::String(exception.what()),
        };
        error = failure.scope + ": " + failure.message;
        return std::nullopt;
    } catch (...) {
        const PluginLoadError failure{
            "pluginInstance",
            "VST3 instance creation failed with an unknown exception.",
        };
        error = failure.scope + ": " + failure.message;
        return std::nullopt;
    }
    if (candidate == nullptr) {
        const PluginLoadError failure{
            "pluginInstance",
            instanceError.isNotEmpty() ? instanceError
                                       : "The VST3 host could not create a plugin instance.",
        };
        error = failure.scope + ": " + failure.message;
        return std::nullopt;
    }

    if (request.observer) request.observer(LoadPhase::preparing);
    auto live = std::unique_ptr<LivePluginRack>(new LivePluginRack());
    live->plugin = candidate;
    candidate->setPlayHead(&live->playHead);
    LivePluginRack::ProcessorLayout layout;
    if (const auto configurationError = LivePluginRack::configureProcessor(
            *candidate, sampleRate, blockSize, request.mode, request.sidechainInput, layout)) {
        error = configurationError->scope + ": " + configurationError->message;
        return std::nullopt;
    }

    auto candidateProgramCount = 0;
    try {
        candidateProgramCount = std::max(0, candidate->getNumPrograms());
    } catch (...) {
    }
    auto candidateHasEditor = false;
    try {
        candidateHasEditor = candidate->hasEditor();
    } catch (...) {
    }
    const auto candidateParameterCount =
        static_cast<std::size_t>(candidate->getParameters().size());
    live->pendingMidi.reset();
    const auto inputChannels = candidate->getMainBusNumInputChannels();
    const auto outputChannels = candidate->getMainBusNumOutputChannels();
    juce::String parameterQueueError;
    if (!live->allocateParameterQueue(candidateParameterCount, parameterQueueError)) {
        error = "parameterQueue: " + parameterQueueError;
        return std::nullopt;
    }
    live->cachedParameterCount.store(candidateParameterCount, std::memory_order_release);
    live->staticState.reset();
    live->staticStateDirty.store(true, std::memory_order_release);
    live->staticParameterValuesLoaded = true;
    live->automationActive.store(false, std::memory_order_release);
    live->adoptProcessorLayout(layout, blockSize);
    live->controlBuffer.setSize(live->processChannelCount, blockSize);
    live->preparedLatencySamples = std::max(0, live->plugin->getLatencySamples());
    const auto tailSeconds = live->plugin->getTailLengthSeconds();
    live->preparedTailSamples =
        std::isfinite(tailSeconds) && tailSeconds > 0.0
            ? static_cast<int>(std::min(sampleRate * 30.0, std::ceil(tailSeconds * sampleRate)))
            : 0;
    {
        const juce::ScopedLock statusGuard(live->statusLock);
        live->pluginDeviceId = request.deviceId;
        live->pluginPath = request.path;
        live->pluginName = description->name;
    }
    live->pluginIdentity = PluginIdentity{request.path, request.pluginIdentifier};
    const auto processPayload =
        encodeCrashBreadcrumb({request.deviceId.toStdString(), request.path.toStdString(),
                               description->name.toStdString(), "process"});
    live->processBreadcrumbLength =
        processPayload.size() < live->processBreadcrumb.size() ? processPayload.size() : 0;
    std::copy_n(processPayload.data(), live->processBreadcrumbLength,
                live->processBreadcrumb.data());
    live->preparedSampleRate.store(sampleRate, std::memory_order_release);
    live->preparedBlockSize.store(blockSize, std::memory_order_release);
    live->pluginInputChannels.store(inputChannels, std::memory_order_release);
    live->pluginOutputChannels.store(outputChannels, std::memory_order_release);
    live->pluginIsInstrument.store(description->isInstrument, std::memory_order_release);
    live->cachedProgramCount.store(candidateProgramCount, std::memory_order_release);
    live->cachedHasEditor.store(candidateHasEditor, std::memory_order_release);
    live->bypassed.store(false, std::memory_order_release);
    live->panicPending.store(true, std::memory_order_release);
    live->bypassedBlocks.store(0, std::memory_order_release);
    live->processedBlocks.store(0, std::memory_order_release);
    live->transitionBlocks.store(0, std::memory_order_release);
    live->loaded.store(true, std::memory_order_release);
    live->loadCount.store(1, std::memory_order_release);
    BuildingPluginRack building(std::move(live));
    building.loadObserver = request.observer;
    return building;
}

bool BuildingPluginRack::applyStateData(const PluginStateData& state,
                                        const std::optional<juce::String>& stateFilePath,
                                        juce::String& error) noexcept {
    if (live == nullptr || live->plugin == nullptr) {
        error = "No VST3 plugin is loaded.";
        return false;
    }
    const ScopedCrashBreadcrumb breadcrumb(live->crashBreadcrumbPayload("state"), true);
    if (live->isAutomationActive()) {
        error = "device state editing is unavailable during automation read";
        return false;
    }
    PluginStateData staticProjection;
    try {
        staticProjection = state;
        if (staticProjection.stateData.isEmpty()) {
            const juce::SpinLock::ScopedLockType lock(live->callbackGuard);
            const auto& parameters = live->plugin->getParameters();
            const auto existingCount = staticProjection.parameterValues.size();
            staticProjection.parameterValues.reserve(
                std::max(existingCount, static_cast<std::size_t>(parameters.size())));
            for (auto index = existingCount; index < static_cast<std::size_t>(parameters.size());
                 ++index) {
                const auto* parameter = parameters[static_cast<int>(index)];
                staticProjection.parameterValues.push_back(
                    parameter != nullptr ? parameter->getDefaultValue() : 0.0f);
            }
        }
    } catch (...) {
        error = "plugin static state projection could not be prepared";
        return false;
    }
    try {
        FaultInjection::before(FaultStage::stateApply);
    } catch (const std::exception& exception) {
        error =
            "Fault injection interrupted VST3 state application: " + juce::String(exception.what());
        return false;
    } catch (...) {
        error = "Fault injection interrupted VST3 state application.";
        return false;
    }
    const auto restoresOpaqueState = !state.stateData.isEmpty();
    if (loadObserver) loadObserver(LoadPhase::restoring);
    if (restoresOpaqueState) {
        {
            const juce::SpinLock::ScopedLockType lock(live->callbackGuard);
            if (live->plugin == nullptr) {
                error = "No VST3 plugin is loaded.";
                return false;
            }
            live->clearQueuedParameters();
            live->staticStateDirty.store(true, std::memory_order_release);
            live->plugin->setStateInformation(state.stateData.getData(),
                                              static_cast<int>(state.stateData.getSize()));
        }
        if (!live->updateParameterCount()) {
            error = "The plugin parameter change queue could not be grown.";
            return false;
        }
    }
    applyParameterValues(state.parameterValues);
    setBypassed(state.bypassed);
    {
        const juce::SpinLock::ScopedLockType lock(live->callbackGuard);
        live->staticState = std::move(staticProjection);
        live->staticStateDirty.store(!restoresOpaqueState, std::memory_order_release);
        live->staticParameterValuesLoaded = !restoresOpaqueState;
    }
    live->persistedProgramIndexValue = state.programIndex;
    live->persistedStateHashValue = computePluginStateHash(stateFilePath);
    return true;
}

bool BuildingPluginRack::applyPersistedState(const PluginStateSpec& state, juce::String& error) {
    if (live == nullptr || live->plugin == nullptr) {
        error = "No VST3 plugin is loaded.";
        return false;
    }
    PluginStateData raw;
    try {
        raw.parameterValues = state.parameterValues;
        raw.bypassed = state.bypassed;
        raw.programIndex = state.programIndex;
        if (state.stateFilePath.has_value() && state.stateFilePath->isNotEmpty()) {
            const juce::File file(*state.stateFilePath);
            if (!file.loadFileAsData(raw.stateData)) {
                error = "VST3 state file could not be read: " + *state.stateFilePath;
                return false;
            }
        }
    } catch (const std::exception& exception) {
        error = "VST3 state file could not be read: " + juce::String(exception.what());
        return false;
    } catch (...) {
        error = "VST3 state file could not be read.";
        return false;
    }
    return applyStateData(raw, state.stateFilePath, error);
}

bool BuildingPluginRack::applyProgram(const std::uint32_t programIndex, juce::String& error) {
    if (live == nullptr || live->plugin == nullptr) {
        error = "No VST3 plugin is loaded.";
        return false;
    }
    if (live->isAutomationActive()) {
        error = "device state editing is unavailable during automation read";
        return false;
    }
    {
        const juce::SpinLock::ScopedLockType lock(live->callbackGuard);
        try {
            const auto programCount = live->plugin->getNumPrograms();
            if (programIndex >= static_cast<std::uint32_t>(std::max(0, programCount))) {
                error = "Plugin program index is out of range.";
                return false;
            }
            live->staticStateDirty.store(true, std::memory_order_release);
            live->plugin->setCurrentProgram(static_cast<int>(programIndex));
        } catch (const std::exception& exception) {
            error = "VST3 program change raised an exception: " + juce::String(exception.what());
            return false;
        } catch (...) {
            error = "VST3 program change failed with an unknown exception.";
            return false;
        }
    }
    live->persistedProgramIndexValue = programIndex;
    live->persistedStateHashValue.clear();
    return live->updateParameterCount();
}

void BuildingPluginRack::applyParameterValues(const std::vector<float>& values) {
    if (live == nullptr || live->plugin == nullptr) return;
    std::size_t count = 0;
    {
        const juce::SpinLock::ScopedLockType lock(live->callbackGuard);
        const auto& parameters = live->plugin->getParameters();
        count = std::min(values.size(), static_cast<std::size_t>(parameters.size()));
        for (std::size_t offset = 0; offset < count; ++offset) {
            auto* parameter = parameters[static_cast<int>(offset)];
            if (parameter == nullptr) continue;
            const auto target = values[offset];
            if (!std::isfinite(target)) continue;
            const auto current = parameter->getValue();
            if (std::isfinite(current) && std::abs(target - current) <= 0.000001f) continue;
            parameter->setValue(juce::jlimit(0.0f, 1.0f, target));
        }
        live->staticStateDirty.store(true, std::memory_order_release);
    }
    (void)live->updateParameterCount();
}

void BuildingPluginRack::setBypassed(const bool bypassed) {
    if (live != nullptr) live->setBypassed(bypassed);
}

bool BuildingPluginRack::isInstrument() const noexcept {
    return live != nullptr && live->isInstrument();
}

std::shared_ptr<LivePluginRack> BuildingPluginRack::publish() && {
    return std::shared_ptr<LivePluginRack>(std::move(live));
}

}  // namespace riffra
