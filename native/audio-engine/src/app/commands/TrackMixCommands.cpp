#include <optional>

#include "app/AudioCommandDispatcher.h"
#include "timeline/TimelineEngine.h"

namespace riffra {
namespace {

std::optional<float> toFloat(const std::optional<double>& value) {
    return value.has_value() ? std::optional<float>(static_cast<float>(*value)) : std::nullopt;
}

}  // namespace

void AudioCommandDispatcher::handle(const PreviewChannelMixCommand& command,
                                    CommandResponder responder) {
    juce::String error;
    if (!context.timelineEngine.setChannelMixControl(command.owner, toFloat(command.gainDb),
                                                     toFloat(command.pan), error)) {
        responder.fail("trackMix", error, "mixer.channel.preview");
        return;
    }
    responder.respond(MixAckSpec{});
}

void AudioCommandDispatcher::handle(const PreviewSendLevelCommand& command,
                                    CommandResponder responder) {
    juce::String error;
    if (!context.timelineEngine.setSendLevelControl(command.sendId,
                                                    static_cast<float>(command.levelDb), error)) {
        responder.fail("sendMix", error, "mixer.send.preview");
        return;
    }
    responder.respond(MixAckSpec{});
}

void AudioCommandDispatcher::handle(const PreviewAutomationValueCommand& command,
                                    CommandResponder responder) {
    juce::String error;
    std::optional<float> value;
    if (command.value.has_value()) value = static_cast<float>(*command.value);
    if (!context.timelineEngine.previewAutomationValue(
            command.kind, command.id, command.parameterId, value, command.previewToken, error)) {
        responder.fail("automationPreview", error, "automation.preview");
        return;
    }
    responder.respond(MixAckSpec{});
}

}  // namespace riffra
