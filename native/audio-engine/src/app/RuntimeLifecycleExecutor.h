#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <deque>
#include <functional>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <unordered_map>

namespace riffra {

/// Owns the serial execution boundary for every operation that can enter
/// third-party VST lifecycle code. The command reader only enqueues work; it
/// never joins a lifecycle worker or calls a plugin directly.
///
/// A stuck third-party VST (constructor, destructor, editor, or parameter
/// path) must never wedge the engine permanently. Bounded tasks run
/// under a watchdog: when the running task exceeds its deadline the
/// [`RuntimeLifecycleExecutor::setTimeoutHandler`] callback fires so the owner
/// can terminate the process; the Rust supervisor treats the lost transport
/// as a restart condition and recovers in emergency-mute state. The watchdog
/// is deliberately coarse (third-party code cannot be interrupted safely);
/// process-level isolation is the recovery boundary. Graph loads have no native
/// deadline; Rust owns their progress, stall reporting and termination.
class RuntimeLifecycleExecutor final {
public:
    using Task = std::function<void()>;
    /// Dispatches a serialized lifecycle task onto the thread that owns VST3
    /// interactions.
    using TaskDispatcher = std::function<void(Task)>;
    using TimeoutHandler = std::function<void()>;
    /// Runs when the executor stops so in-flight graph loads can be cancelled.
    using StopHandler = std::function<void()>;

    /// Thread that executes a state task within the serialized lifecycle boundary.
    enum class TaskThread { owner, control };

    enum class StateSubmitResult {
        accepted,
        coalesced,
        droppedCapacity,
        stopping,
        invalid,
    };

    /// The watchdog resolution (how often the running task is re-checked).
    static constexpr std::chrono::milliseconds kWatchdogGranularity{25};

    /// Creates a lifecycle executor. When supplied, `dispatcher` runs each
    /// task while the worker remains responsible for sequencing and watchdog
    /// supervision.
    explicit RuntimeLifecycleExecutor(TaskDispatcher dispatcher = {});
    ~RuntimeLifecycleExecutor();

    RuntimeLifecycleExecutor(const RuntimeLifecycleExecutor&) = delete;
    RuntimeLifecycleExecutor& operator=(const RuntimeLifecycleExecutor&) = delete;

    /// Enqueues a lifecycle task that must finish within `timeout` of starting
    /// to execute. Exceeding the timeout invokes the timeout handler once.
    [[nodiscard]] bool submit(Task task, std::chrono::milliseconds timeout);
    /// Executes a graph load on the lifecycle worker. The load marshals the
    /// individual plugin lifecycle steps that need the owner thread itself, so
    /// the owner dispatcher is not applied to the load as a whole.
    [[nodiscard]] bool submitLoad(Task task);
    /// Enqueues owner-thread work with separate execution and queue-start
    /// deadlines. `onExpired` runs instead if `queueTimeout` passes while
    /// queued or waiting for the owner thread; `watchdogTimeout` remains the
    /// existing execution watchdog budget.
    [[nodiscard]] bool submitWithQueueDeadline(Task task, std::chrono::milliseconds watchdogTimeout,
                                               std::chrono::milliseconds queueTimeout,
                                               Task onExpired);
    /// Runs control work on the worker in the same FIFO, leaving the Message
    /// Thread available during realtime completion waits, with separate
    /// execution and queue-start deadlines.
    [[nodiscard]] bool submitControl(Task task, std::chrono::milliseconds watchdogTimeout,
                                     std::chrono::milliseconds queueTimeout, Task onExpired);
    /// Enqueues work whose duration is determined by captured media length.
    /// The watchdog measures the time since the last call to
    /// [`RuntimeLifecycleExecutor::reportProgress`], rather than the total
    /// task duration. A task that stops reporting progress is still treated as
    /// a stalled third-party lifecycle call.
    [[nodiscard]] bool submitWithProgress(Task task, std::chrono::milliseconds stallTimeout);
    /// Reports that the current progress-aware task completed another bounded
    /// unit of work. Calls made outside such a task are ignored.
    void reportProgress() noexcept;
    /// Enqueues a latest-value state event. Events with the same key replace
    /// one another, and a bounded state lane prevents parameter floods from
    /// delaying lifecycle work. State events are time-bounded like lifecycle
    /// tasks.
    [[nodiscard]] StateSubmitResult submitState(std::string key, Task task,
                                                std::chrono::milliseconds timeout,
                                                TaskThread thread = TaskThread::owner);
    /// Installs the handler invoked when a running task exceeds its timeout.
    /// The default handler terminates the process. The handler runs on the
    /// watchdog thread and must never block.
    void setTimeoutHandler(TimeoutHandler handler) noexcept;
    /// Installs the handler invoked once when the executor stops.
    void setStopHandler(StopHandler handler) noexcept;
    [[nodiscard]] bool isBusy() const noexcept;
    [[nodiscard]] bool waitForIdle(std::chrono::milliseconds timeout) noexcept;
    void requestStop() noexcept;
    void join() noexcept;

private:
    struct TimedTask {
        Task task;
        std::optional<std::chrono::milliseconds> watchdogTimeout;
        bool usesProgressWatchdog = false;
        bool dispatchToOwner = true;
        std::chrono::steady_clock::time_point queueDeadline{};
        Task onExpired;
    };

    [[nodiscard]] bool enqueue(Task task, std::optional<std::chrono::milliseconds> watchdogTimeout,
                               std::chrono::milliseconds queueTimeout, bool usesProgressWatchdog,
                               bool dispatchToOwner, Task onExpired = {});
    void run();
    void watch();

    static constexpr std::size_t kStateTaskLimit = 256;
    mutable std::mutex mutex;
    std::condition_variable wake;
    std::condition_variable idleChanged;
    std::deque<TimedTask> lifecycleTasks;
    std::deque<std::string> stateOrder;
    std::unordered_map<std::string, TimedTask> stateTasks;
    TaskDispatcher taskDispatcher;
    TimeoutHandler timeoutHandler;
    StopHandler stopHandler;
    bool stopping = false;
    bool running = false;
    bool currentTaskTimedOut = false;
    bool currentTaskUsesProgressWatchdog = false;
    std::chrono::steady_clock::time_point currentTaskStarted{};
    std::chrono::steady_clock::time_point currentTaskLastProgress{};
    std::optional<std::chrono::milliseconds> currentTaskTimeout;
    // Threads are declared after every piece of state they can observe and
    // are started in the constructor body, once the complete object exists.
    std::thread worker;
    std::thread watchdog;
};

}  // namespace riffra
