#pragma once

#include <functional>
#include <utility>

namespace riffra {

/// One VST3 lifecycle step that may need the thread owning plugin interaction.
using PluginStep = std::function<void()>;

/// Runs one plugin lifecycle step on that thread.
///
/// An empty dispatch runs the step on the calling thread, which is what
/// headless rendering and tests use. The serving engine installs
/// [`dispatchPluginStepToMessageThread`], so graph preparation can run on the
/// lifecycle worker while each individual step occupies the message thread only
/// for its own duration.
using PluginStepDispatch = std::function<void(PluginStep)>;

/// Runs the step through `dispatch`, or directly when none is installed.
inline void runPluginStep(const PluginStepDispatch& dispatch, PluginStep step) {
    if (dispatch)
        dispatch(std::move(step));
    else
        step();
}

/// Runs one plugin step on the JUCE message thread and waits for it.
///
/// When the message thread is unavailable the runtime cannot continue safely,
/// so this terminates the sidecar exactly as the lifecycle owner dispatcher
/// does.
void dispatchPluginStepToMessageThread(PluginStep step);

}  // namespace riffra
