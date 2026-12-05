#pragma once

#include <functional>
#include <utility>

namespace riffra {

using PluginStep = std::function<void()>;
using PluginStepDispatch = std::function<void(PluginStep)>;

inline void runPluginStep(const PluginStepDispatch& dispatch, PluginStep step) {
    if (dispatch)
        dispatch(std::move(step));
    else
        step();
}

void dispatchPluginStepToMessageThread(PluginStep step);

}  // namespace riffra
