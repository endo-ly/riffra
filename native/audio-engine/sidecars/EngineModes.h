#pragma once

#include <JuceHeader.h>

namespace riffra {

int runAudioMode(const juce::StringArray& arguments, bool protocolIsolated);
int runRenderMode(const juce::StringArray& arguments, bool protocolIsolated);
int runPluginScanMode(const juce::StringArray& arguments, bool protocolIsolated);

}  // namespace riffra
