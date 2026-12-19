#include "PluginEditorHost.h"

#include <cstdlib>
#include <exception>
#include <mutex>
#include <new>

#include "FaultInjection.h"

namespace riffra {

juce::Point<int> computeEditorWindowPosition(const juce::Point<int> logicalCenter,
                                             const int windowWidth, const int windowHeight,
                                             const juce::Rectangle<int>& displayArea) noexcept {
    auto x = logicalCenter.x - windowWidth / 2;
    auto y = logicalCenter.y - windowHeight / 2;
    if (!displayArea.isEmpty()) {
        if (windowWidth <= displayArea.getWidth())
            x = juce::jlimit(displayArea.getX(), displayArea.getRight() - windowWidth, x);
        else
            x = displayArea.getX();

        if (windowHeight <= displayArea.getHeight())
            y = juce::jlimit(displayArea.getY(), displayArea.getBottom() - windowHeight, y);
        else
            y = displayArea.getY();
    }
    return {x, y};
}

class PluginEditorHost::ProcessorListener final : public juce::AudioProcessorListener {
public:
    explicit ProcessorListener(PluginEditorHost& target) : host(target) {}

    void audioProcessorParameterChanged(juce::AudioProcessor*, const int parameterIndex,
                                        const float) override {
        if (host.rack.isAutomationActive() || host.rack.isHostEditInProgress()) return;
        if (host.rack.consumeHostAppliedParameter(parameterIndex)) return;
        host.scheduleObservation();
    }

    void audioProcessorChanged(juce::AudioProcessor*, const ChangeDetails& details) override {
        if (host.rack.isAutomationActive() || host.rack.isHostEditInProgress() ||
            (!details.nonParameterStateChanged && !details.programChanged))
            return;
        host.scheduleObservation();
    }

private:
    PluginEditorHost& host;
};

class PluginEditorHost::EditorWindow final : public juce::DocumentWindow {
public:
    EditorWindow(const juce::String& title, std::unique_ptr<juce::AudioProcessorEditor> editor,
                 PluginEditorHost& owner, const std::optional<EditorWindowAnchorSpec> windowAnchor)
        : DocumentWindow(title, juce::Colours::black, juce::DocumentWindow::closeButton),
          host(owner) {
        auto* editorView = editor.get();
        setUsingNativeTitleBar(true);
        setContentOwned(editor.release(), true);
        setResizable(editorView->isResizable(), false);
        if (windowAnchor.has_value()) {
            const auto& displays = juce::Desktop::getInstance().getDisplays();
            const juce::Point<int> physicalPoint(windowAnchor->x, windowAnchor->y);
            const auto* display = displays.getDisplayForPoint(physicalPoint, true);
            if (display == nullptr) display = displays.getPrimaryDisplay();
            if (display != nullptr) {
                const auto logicalCenter = displays.physicalToLogical(physicalPoint, display);
                setTopLeftPosition(computeEditorWindowPosition(logicalCenter, getWidth(),
                                                               getHeight(), display->userArea));
            } else {
                centreWithSize(getWidth(), getHeight());
            }
        } else {
            centreWithSize(getWidth(), getHeight());
        }
        setVisible(true);
    }

    void closeButtonPressed() override {
        auto self = host.shared_from_this();
        juce::MessageManager::callAsync([self = std::move(self)] {
            if (self->closeOnMessageThread() && self->onClosed) self->onClosed();
        });
    }

private:
    PluginEditorHost& host;
};

PluginEditorHost::PluginEditorHost(std::shared_ptr<LivePluginRack> pluginRack,
                                   ObservationCallback observationCallback,
                                   ClosedCallback closedCallback)
    : rackOwner(std::move(pluginRack)),
      rack(*rackOwner),
      onObservation(std::move(observationCallback)),
      onClosed(std::move(closedCallback)),
      listener(std::make_unique<ProcessorListener>(*this)) {
    closingCompleted.signal();
}

PluginEditorHost::~PluginEditorHost() {
    auto* messageManager = juce::MessageManager::getInstanceWithoutCreating();
    if (messageManager == nullptr) {
        if (window != nullptr) std::_Exit(125);
        return;
    }
    if (messageManager->isThisTheMessageThread()) {
        (void)closeOnMessageThread();
        return;
    }
    if (window != nullptr) std::_Exit(125);
}

bool PluginEditorHost::open(juce::String& error,
                            const std::optional<EditorWindowAnchorSpec> windowAnchor) {
    const auto result = std::make_shared<juce::String>();
    const auto self = shared_from_this();
    if (!runOnMessageThread(
            [self, result, windowAnchor] { self->openOnMessageThread(*result, windowAnchor); },
            error))
        return false;
    error = *result;
    return error.isEmpty();
}

bool PluginEditorHost::close() {
    juce::String ignored;
    const auto self = shared_from_this();
    const auto closed = std::make_shared<std::atomic<bool>>(false);
    if (!runOnMessageThread(
            [self, closed] {
                closed->store(self->closeOnMessageThread(), std::memory_order_release);
            },
            ignored) ||
        !closed->load(std::memory_order_acquire)) {
        std::_Exit(125);
    }
    return true;
}

bool PluginEditorHost::waitForClosingState(const int timeoutMs) const {
    return closingCompleted.wait(timeoutMs) && closingSucceeded.load(std::memory_order_acquire);
}

bool PluginEditorHost::runOnMessageThread(std::function<void()> operation, juce::String& error) {
    auto* messageManager = juce::MessageManager::getInstanceWithoutCreating();
    if (messageManager == nullptr) {
        error = "The plugin editor message loop is unavailable.";
        return false;
    }
    if (messageManager->isThisTheMessageThread()) {
        operation();
        return true;
    }

    struct Dispatch final {
        std::function<void()> operation;
        juce::WaitableEvent completed;
        std::exception_ptr exception;
        std::mutex exceptionLock;
    };
    const auto dispatch = std::make_shared<Dispatch>();
    dispatch->operation = std::move(operation);
    if (!juce::MessageManager::callAsync([dispatch] {
            try {
                dispatch->operation();
            } catch (...) {
                const std::lock_guard lock(dispatch->exceptionLock);
                dispatch->exception = std::current_exception();
            }
            dispatch->completed.signal();
        })) {
        error = "The plugin editor command could not reach the message thread.";
        return false;
    }
    constexpr int kMessageThreadTimeoutMs = 15'000;
    if (!dispatch->completed.wait(kMessageThreadTimeoutMs)) {
        error = "The plugin editor message thread did not complete within 15 seconds.";
        return false;
    }
    {
        const std::lock_guard lock(dispatch->exceptionLock);
        if (dispatch->exception != nullptr) {
            error = "The plugin editor message-thread operation raised an exception.";
            return false;
        }
    }
    return true;
}

void PluginEditorHost::openOnMessageThread(
    juce::String& error, const std::optional<EditorWindowAnchorSpec> windowAnchor) {
    jassert(juce::MessageManager::getInstance()->isThisTheMessageThread());
    if (window != nullptr) {
        window->toFront(true);
        return;
    }

    FaultInjection::before(FaultStage::editorOpen);
    std::unique_ptr<juce::AudioProcessorEditor> editor(rack.createEditorIfNeeded(error));
    if (editor == nullptr) {
        if (error.isEmpty()) error = "The loaded VST3 does not provide an editor.";
        return;
    }
    try {
        window = std::make_unique<EditorWindow>(rack.currentPluginName(), std::move(editor), *this,
                                                windowAnchor);
        rack.addProcessorListener(*listener);
        stateTimer.start();
    } catch (const std::exception& exception) {
        error =
            "VST3 editor window creation raised an exception: " + juce::String(exception.what());
    } catch (...) {
        error = "VST3 editor window creation failed with an unknown exception.";
    }
}

bool PluginEditorHost::closeOnMessageThread() {
    jassert(juce::MessageManager::getInstance()->isThisTheMessageThread());
    if (window == nullptr) return true;
    observationDirty = false;
    stateTimer.stop();
    if (listener != nullptr) rack.removeProcessorListener(*listener);
    try {
        FaultInjection::before(FaultStage::destroy);
    } catch (...) {
        return false;
    }
    window.reset();
    if (onObservation && rack.isAutomationActive()) {
        closingSucceeded.store(false, std::memory_order_release);
        closingCompleted.reset();
        pendingClosingState = true;
        deferredOwner = shared_from_this();
        stateTimer.start();
    } else {
        publishClosingObservation();
    }
    return true;
}

void PluginEditorHost::scheduleObservation() {
    observationDirty = true;
    rack.markStateDirty();
    lastObservationChangeMs.store(juce::Time::getMillisecondCounter(), std::memory_order_release);
    stateTimer.start();
}

void PluginEditorHost::publishObservation() {
    if (!onObservation || rack.isAutomationActive()) return;
    const auto token = rack.nextEditToken();
    juce::String error;
    auto state = rack.captureState(error);
    PluginStateObservation observation;
    observation.editToken = token;
    observation.state = std::move(state);
    observation.error = error;
    onObservation(std::move(observation));
}

void PluginEditorHost::publishClosingObservation() {
    if (!onObservation) {
        closingSucceeded.store(true, std::memory_order_release);
        closingCompleted.signal();
        return;
    }
    if (rack.isAutomationActive()) return;
    // Plugins may commit edits while their editor is destroyed and may change their state without
    // notifying the host, so the closing state is captured fresh from the plugin.
    rack.markStateDirty();
    const auto token = rack.nextEditToken();
    juce::String error;
    auto state = rack.captureState(error);
    PluginStateObservation observation;
    observation.editToken = token;
    observation.isFinal = true;
    observation.sourcePluginPath = rack.identity().path;
    observation.state = std::move(state);
    observation.error = error;
    const auto succeeded = observation.state.has_value();
    onObservation(std::move(observation));
    closingSucceeded.store(succeeded, std::memory_order_release);
    closingCompleted.signal();
}

}  // namespace riffra
