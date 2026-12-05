#include "PluginThreadDispatch.h"

#include <JuceHeader.h>

#include <cstdlib>
#include <utility>

namespace riffra {

void dispatchPluginStepToMessageThread(PluginStep step) {
    if (!juce::MessageManager::callSync([step = std::move(step)]() mutable { step(); }))
        std::_Exit(125);
}

}  // namespace riffra
