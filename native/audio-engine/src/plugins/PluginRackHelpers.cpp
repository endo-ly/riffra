#include "PluginRackHelpers.h"

#include <juce_cryptography/juce_cryptography.h>

#include <algorithm>
#include <string>

#include "BuildingPluginRack.h"
#include "LivePluginRack.h"

namespace riffra {
namespace {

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

}  // namespace

std::optional<juce::PluginDescription> selectPluginComponent(
    const juce::OwnedArray<juce::PluginDescription>& descriptions, const juce::String& identifier) {
    std::optional<juce::PluginDescription> selected;
    for (const auto* description : descriptions) {
        if (description == nullptr) continue;
        const auto matches = identifier.isEmpty()
                                 ? !selected.has_value()
                                 : descriptionMatchesIdentifier(*description, identifier);
        if (matches && !selected.has_value()) selected = *description;
    }
    return selected;
}

juce::CriticalSection& vst3ModuleLock() {
    static juce::CriticalSection lock;
    return lock;
}

std::string computePluginStateHash(const std::optional<juce::String>& stateFilePath) {
    if (!stateFilePath.has_value() || stateFilePath->isEmpty()) return {};
    const juce::File file(*stateFilePath);
    juce::MemoryBlock data;
    if (!file.existsAsFile() || !file.loadFileAsData(data) || data.isEmpty()) return "<unreadable>";
    const auto encoded = juce::Base64::toBase64(data.getData(), data.getSize());
    const auto digest = juce::SHA256(encoded.toUTF8()).toHexString().toStdString();
    return digest.substr(0, 16);
}

PluginReuseBranch classifyPluginReuse(const LivePluginRack& existing,
                                      const PluginStateSpec& state) {
    if (state.acknowledgedEditToken.has_value() &&
        *state.acknowledgedEditToken <= existing.latestEditToken() &&
        state.programIndex == existing.persistedProgramIndex())
        return PluginReuseBranch::acknowledged;
    if (state.programIndex == existing.persistedProgramIndex() &&
        computePluginStateHash(state.stateFilePath) == existing.persistedStateHash())
        return PluginReuseBranch::parameterUpdate;
    return PluginReuseBranch::rebuild;
}

void applyPluginReuse(LivePluginRack& existing, const PluginStateSpec& state,
                      const PluginReuseBranch branch) {
    if (branch == PluginReuseBranch::acknowledged) {
        existing.setBypassed(state.bypassed);
        if (state.acknowledgedEditToken.has_value() &&
            *state.acknowledgedEditToken == existing.latestEditToken())
            existing.updatePersistedStateHash(computePluginStateHash(state.stateFilePath));
        return;
    }
    if (branch != PluginReuseBranch::parameterUpdate) return;
    const auto current = existing.readParameterValues();
    const auto count = std::min(state.parameterValues.size(), current.size());
    for (std::size_t index = 0; index < count; ++index) {
        const auto target = state.parameterValues[index];
        if (!std::isfinite(target)) continue;
        if (std::isfinite(current[index]) && std::abs(target - current[index]) <= 0.000001f)
            continue;
        (void)existing.enqueueParameterUpdate(static_cast<int>(index), target);
    }
    existing.setBypassed(state.bypassed);
}

bool applyBuildingPluginState(BuildingPluginRack& building, const PluginStateSpec& state,
                              const std::optional<std::uint32_t> existingProgramIndex,
                              juce::String& error) {
    const auto programChanged =
        state.programIndex.has_value() && state.programIndex != existingProgramIndex;
    if (programChanged) {
        if (!building.applyProgram(*state.programIndex, error)) return false;
        building.setBypassed(state.bypassed);
        return true;
    }
    if (state.stateFilePath.has_value() && state.stateFilePath->isNotEmpty()) {
        if (!building.applyPersistedState(state, error)) return false;
        building.applyParameterValues(state.parameterValues);
        building.setBypassed(state.bypassed);
        return true;
    }
    if (state.programIndex.has_value()) {
        if (!building.applyProgram(*state.programIndex, error)) return false;
        building.setBypassed(state.bypassed);
        return true;
    }
    building.applyParameterValues(state.parameterValues);
    building.setBypassed(state.bypassed);
    return true;
}

}  // namespace riffra
