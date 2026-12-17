#include <JuceHeader.h>

#include <iostream>

#include "EngineModes.h"
#include "protocol/AudioProtocol.h"
#include "protocol/ProtocolChannel.h"

namespace riffra {

namespace {

constexpr auto kUsage =
    "Usage: riffra-engine <mode> [options]\n"
    "       riffra-engine --serve ...\n"
    "       riffra-engine --probe\n"
    "       riffra-engine --probe-channels --audio-driver <driver> [--input-device ...] "
    "[--output-device ...]\n"
    "       riffra-engine --render\n"
    "       riffra-engine --scan <vst3-path>\n"
    "       riffra-engine --validate-load <vst3-path>\n"
    "       riffra-engine --probe-sidechain <vst3-path>\n"
    "       riffra-engine --describe-parameters <vst3-path> <request.json>";

int runMain(const juce::StringArray& arguments, const bool protocolIsolated) {
    if (arguments.size() < 2) {
        std::cerr << kUsage << std::endl;
        return 1;
    }
    const auto command = arguments[1];
    if (command == "--help" || command == "-h") {
        std::cerr << kUsage << std::endl;
        return 0;
    }
    if (command == "--serve" || command == "--probe" || command == "--probe-channels")
        return runAudioMode(arguments, protocolIsolated);
    if (command == "--render") return runRenderMode(arguments, protocolIsolated);
    if (command == "--scan" || command == "--validate-load" || command == "--probe-sidechain" ||
        command == "--describe-parameters")
        return runPluginScanMode(arguments, protocolIsolated);
    std::cerr << kUsage << std::endl;
    return 1;
}

}  // namespace

}  // namespace riffra

#if JUCE_WINDOWS
int wmain(int argc, wchar_t* argv[]) {
    const auto protocolIsolated = riffra::isolateProtocolChannel();
    riffra::ignoreBrokenPipeSignal();
    juce::StringArray arguments;
    for (int index = 0; index < argc; ++index) arguments.add(argv[index]);
    return riffra::runMain(arguments, protocolIsolated);
}
#else
int main(int argc, char* argv[]) {
    const auto protocolIsolated = riffra::isolateProtocolChannel();
    riffra::ignoreBrokenPipeSignal();
    juce::StringArray arguments;
    for (int index = 0; index < argc; ++index) arguments.add(juce::String::fromUTF8(argv[index]));
    return riffra::runMain(arguments, protocolIsolated);
}
#endif
