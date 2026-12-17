#include <JuceHeader.h>

#include <cstdint>
#include <iostream>
#include <string>
#include <thread>

#include "contract/ContractReader.h"
#include "contract/ExecutionGraphDecoder.h"
#include "contract/SidecarMessages.h"
#include "protocol/AudioProtocol.h"
#include "protocol/ProtocolChannel.h"
#include "protocol/SidecarWatchdog.h"
#include "render/OfflineRenderer.h"

namespace {

constexpr auto kRenderOperation = "renderTimelineOffline";

void writeLine(const juce::var& value) {
    riffra::writeProtocolLine(juce::JSON::toString(value, true).toStdString());
}

int reject(const juce::String& kind, const juce::String& message) {
    writeLine(riffra::encodeOfflineRenderError({kind, message, kRenderOperation, {}}));
    return 1;
}

int runRenderWorker(const juce::StringArray& arguments) {
    riffra::ignoreBrokenPipeSignal();
    if (!riffra::isolateProtocolChannel())
        return reject("renderRejected",
                      "Could not isolate the protocol channel on standard output.");
    auto options = arguments;
    std::optional<std::uint32_t> parentPid;
    juce::String optionError;
    if (!riffra::extractParentPidOption(options, parentPid, optionError))
        return reject("renderContract", optionError);
    if (parentPid.has_value()) riffra::exitWhenParentStops(*parentPid);
    juce::ScopedJuceInitialiser_GUI juceInitialiser;
    std::string line;
    if (!std::getline(std::cin, line))
        return reject("renderContract", "Expected one Offline Render request on standard input.");

    const auto envelope = juce::JSON::parse(juce::String::fromUTF8(line.c_str()));
    juce::String type;
    std::uint32_t protocolVersion = 0;
    juce::var payload;
    juce::String contractError;
    riffra::ContractReader envelopeReader(envelope, "", {"type", "protocolVersion", "request"},
                                          contractError);
    if (!envelopeReader.string("type", type) ||
        !envelopeReader.unsigned32("protocolVersion", protocolVersion) ||
        !envelopeReader.object("request", payload) || !envelopeReader.finish())
        return reject("renderContract", contractError);
    if (type != kRenderOperation) return reject("renderContract", "Unknown request type: " + type);
    if (protocolVersion != riffra::kSidecarProtocolVersion)
        return reject("protocol",
                      "Unsupported protocol version " + juce::String(protocolVersion) + ".");
    riffra::OfflineRenderRequestSpec renderRequest;
    if (!riffra::decodeOfflineRenderRequest(payload, renderRequest, contractError))
        return reject("renderContract", contractError);

    juce::AudioFormatManager formats;
    formats.registerBasicFormats();
    juce::String error;
    const auto renderer = riffra::OfflineRenderer::prepare(renderRequest, formats, error);
    if (renderer == nullptr) return reject("renderRejected", error);

    riffra::OfflineRenderer::Result result;
    auto rendered = false;
    riffra::RequestPipeWatcher watcher([&renderer] { renderer->cancel(); });
    std::thread renderThread;
    // Start the render only once the dispatch loop is about to run, so its
    // completion cannot call stopDispatchLoop() before the loop starts.
    if (!juce::MessageManager::callAsync([&] {
            renderThread = std::thread([&] {
                rendered = renderer->render(formats, result, error);
                juce::MessageManager::getInstance()->stopDispatchLoop();
            });
        }))
        return reject("renderRejected", "The render message loop could not be started.");
    juce::MessageManager::getInstance()->runDispatchLoop();
    if (renderThread.joinable()) renderThread.join();
    if (!rendered) return reject("renderRejected", error);

    writeLine(riffra::encodeOfflineRenderComplete(
        {result.frames, static_cast<std::uint32_t>(result.sampleRate), result.automationWarnings}));
    return 0;
}

}  // namespace

#if JUCE_WINDOWS
int wmain(int argc, wchar_t* argv[]) {
    juce::StringArray arguments;
    for (int index = 0; index < argc; ++index) arguments.add(argv[index]);
    return runRenderWorker(arguments);
}
#else
int main(int argc, char* argv[]) {
    juce::StringArray arguments;
    for (int index = 0; index < argc; ++index) arguments.add(juce::String::fromUTF8(argv[index]));
    return runRenderWorker(arguments);
}
#endif
