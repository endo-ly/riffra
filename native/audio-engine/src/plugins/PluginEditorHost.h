#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <functional>
#include <memory>
#include <optional>

#include "LivePluginRack.h"
#include "contract/SidecarCommands.h"

namespace riffra {

[[nodiscard]] juce::Point<int> computeEditorWindowPosition(
    juce::Point<int> logicalCenter, int windowWidth, int windowHeight,
    const juce::Rectangle<int>& displayArea) noexcept;

struct PluginStateObservation final {
    std::optional<PluginStateData> state;
    std::uint64_t editToken = 0;
    bool isFinal = false;
    juce::String sourcePluginPath;
    juce::String error;
};

class PluginEditorHost final : public std::enable_shared_from_this<PluginEditorHost> {
public:
    using ObservationCallback = std::function<void(PluginStateObservation)>;
    /// Runs on the Message Thread after the user closed the editor window.
    using ClosedCallback = std::function<void()>;

    explicit PluginEditorHost(std::shared_ptr<LivePluginRack> rack,
                              ObservationCallback observationCallback = {},
                              ClosedCallback closedCallback = {});
    ~PluginEditorHost();

    bool open(juce::String& error,
              std::optional<EditorWindowAnchorSpec> windowAnchor = std::nullopt);
    bool close();
    /// Waits for the closing snapshot after the audio owner restores automation.
    [[nodiscard]] bool waitForClosingState(int timeoutMs) const;
    /// Whether the editor window is showing. Message Thread only.
    [[nodiscard]] bool isOpen() const noexcept { return window != nullptr; }

private:
    class EditorWindow;
    class ProcessorListener;

    bool runOnMessageThread(std::function<void()> operation, juce::String& error);
    void openOnMessageThread(juce::String& error,
                             std::optional<EditorWindowAnchorSpec> windowAnchor);
    bool closeOnMessageThread();
    void scheduleObservation();
    void publishObservation();
    void publishClosingObservation();
    [[nodiscard]] PluginStateObservation captureObservation(bool isFinal);

    class StateTimer final : private juce::Timer {
    public:
        explicit StateTimer(PluginEditorHost& owner) : host(owner) {}
        void start() {
            if (!isTimerRunning()) startTimer(25);
        }
        void stop() { stopTimer(); }

    private:
        void timerCallback() override {
            auto keepAlive = host.shared_from_this();
            if (host.window != nullptr) host.rack.notifyHostParameterChanges();
            if (host.pendingClosingState && !host.rack.isAutomationActive()) {
                host.pendingClosingState = false;
                host.publishClosingObservation();
                host.deferredOwner.reset();
            }
            if (host.observationDirty.load(std::memory_order_acquire) &&
                !host.rack.isAutomationActive()) {
                const auto now = juce::Time::getMillisecondCounter();
                const auto changedAt = host.lastObservationChangeMs.load(std::memory_order_acquire);
                if (static_cast<std::uint32_t>(now - changedAt) >= 400 &&
                    host.observationDirty.exchange(false, std::memory_order_acq_rel)) {
                    const auto latest =
                        host.lastObservationChangeMs.load(std::memory_order_acquire);
                    if (static_cast<std::uint32_t>(now - latest) >= 400)
                        host.publishObservation();
                    else
                        host.observationDirty.store(true, std::memory_order_release);
                }
            }
            if (host.window == nullptr && !host.pendingClosingState &&
                !host.observationDirty.load(std::memory_order_acquire))
                stop();
        }
        PluginEditorHost& host;
    };

    std::shared_ptr<LivePluginRack> rackOwner;
    LivePluginRack& rack;
    std::shared_ptr<PluginEditorHost> deferredOwner;
    bool pendingClosingState = false;
    std::atomic<bool> observationDirty{false};
    std::atomic<std::uint32_t> lastObservationChangeMs{0};
    mutable juce::WaitableEvent closingCompleted{true};
    std::atomic<bool> closingSucceeded{true};
    ObservationCallback onObservation;
    ClosedCallback onClosed;
    std::unique_ptr<ProcessorListener> listener;
    StateTimer stateTimer{*this};
    std::unique_ptr<EditorWindow> window;
};

}  // namespace riffra
