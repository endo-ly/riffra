#include <gtest/gtest.h>

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <mutex>
#include <thread>
#include <vector>

#include "app/RuntimeLifecycleExecutor.h"

namespace riffra {

namespace {

bool waitForFlag(const std::atomic<bool>& flag, const std::chrono::milliseconds timeout) {
    const auto deadline = std::chrono::steady_clock::now() + timeout;
    while (!flag.load(std::memory_order_acquire) && std::chrono::steady_clock::now() < deadline) {
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return flag.load(std::memory_order_acquire);
}

}  // namespace

TEST(RuntimeLifecycleExecutorTest, ExecutesSubmittedTasksInOrder) {
    RuntimeLifecycleExecutor executor;
    std::mutex valuesLock;
    std::vector<int> values;

    for (int value = 1; value <= 3; ++value) {
        ASSERT_TRUE(executor.submit(
            [&, value] {
                const std::lock_guard lock(valuesLock);
                values.push_back(value);
            },
            std::chrono::seconds(5)));
    }

    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    const std::lock_guard lock(valuesLock);
    EXPECT_EQ(values, (std::vector<int>{1, 2, 3}));
}

TEST(RuntimeLifecycleExecutorTest, DispatchesTasksThroughConfiguredDispatcher) {
    std::atomic<int> dispatches{0};
    std::atomic<int> executions{0};
    RuntimeLifecycleExecutor executor([&](RuntimeLifecycleExecutor::Task task) {
        dispatches.fetch_add(1, std::memory_order_acq_rel);
        task();
    });

    ASSERT_TRUE(executor.submit([&] { executions.fetch_add(1, std::memory_order_acq_rel); },
                                std::chrono::seconds(5)));

    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_EQ(dispatches.load(std::memory_order_acquire), 1);
    EXPECT_EQ(executions.load(std::memory_order_acquire), 1);
}

TEST(RuntimeLifecycleExecutorTest, ExpiresControlTaskBeforeExecutionAfterFifoWait) {
    constexpr auto clientResponseTimeout = std::chrono::milliseconds(300);
    constexpr auto queueStartTimeout = std::chrono::milliseconds(250);
    constexpr auto queueReleaseAfter = std::chrono::milliseconds(500);
    constexpr auto previousNativeQueueTimeout = std::chrono::milliseconds(1000);
    ASSERT_TRUE(queueStartTimeout < clientResponseTimeout);
    ASSERT_TRUE(clientResponseTimeout < queueReleaseAfter);
    ASSERT_TRUE(queueReleaseAfter < previousNativeQueueTimeout);

    RuntimeLifecycleExecutor executor;
    std::atomic<bool> blockerStarted{false};
    std::atomic<bool> releaseBlocker{false};
    std::atomic<bool> taskExecuted{false};
    std::atomic<bool> expirationHandled{false};

    ASSERT_TRUE(executor.submit(
        [&] {
            blockerStarted.store(true, std::memory_order_release);
            while (!releaseBlocker.load(std::memory_order_acquire))
                std::this_thread::sleep_for(std::chrono::milliseconds(1));
        },
        std::chrono::seconds(5)));
    if (!waitForFlag(blockerStarted, std::chrono::seconds(1))) {
        releaseBlocker.store(true, std::memory_order_release);
        FAIL() << "Lifecycle worker did not start the blocker task.";
    }

    ASSERT_TRUE(executor.submitControl(
        [&] { taskExecuted.store(true, std::memory_order_release); }, previousNativeQueueTimeout,
        queueStartTimeout, [&] { expirationHandled.store(true, std::memory_order_release); }));
    std::this_thread::sleep_for(queueReleaseAfter);
    releaseBlocker.store(true, std::memory_order_release);

    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_FALSE(taskExecuted.load(std::memory_order_acquire));
    EXPECT_TRUE(expirationHandled.load(std::memory_order_acquire));
}

TEST(RuntimeLifecycleExecutorTest, ExpiresOwnerTaskWhenDispatchWaitsPastQueueDeadline) {
    std::mutex dispatchMutex;
    std::condition_variable dispatchReady;
    bool dispatchStarted = false;
    bool releaseDispatch = false;
    RuntimeLifecycleExecutor executor([&](RuntimeLifecycleExecutor::Task task) {
        {
            std::unique_lock lock(dispatchMutex);
            dispatchStarted = true;
            dispatchReady.notify_one();
            dispatchReady.wait(lock, [&] { return releaseDispatch; });
        }
        task();
    });
    std::atomic<bool> taskExecuted{false};
    std::atomic<bool> expirationHandled{false};

    ASSERT_TRUE(executor.submitWithQueueDeadline(
        [&] { taskExecuted.store(true, std::memory_order_release); }, std::chrono::seconds(1),
        std::chrono::milliseconds(50),
        [&] { expirationHandled.store(true, std::memory_order_release); }));
    {
        std::unique_lock lock(dispatchMutex);
        if (!dispatchReady.wait_for(lock, std::chrono::seconds(1),
                                    [&] { return dispatchStarted; })) {
            releaseDispatch = true;
            lock.unlock();
            dispatchReady.notify_one();
            FAIL() << "Lifecycle task was not dispatched to the owner thread.";
        }
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(100));
    {
        const std::lock_guard lock(dispatchMutex);
        releaseDispatch = true;
    }
    dispatchReady.notify_one();

    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_FALSE(taskExecuted.load(std::memory_order_acquire));
    EXPECT_TRUE(expirationHandled.load(std::memory_order_acquire));
}

TEST(RuntimeLifecycleExecutorTest, NeverRunsTwoLifecycleTasksConcurrently) {
    RuntimeLifecycleExecutor executor;
    std::atomic<int> active{0};
    std::atomic<int> maximum{0};

    for (int index = 0; index < 8; ++index) {
        ASSERT_TRUE(executor.submit(
            [&] {
                const auto current = active.fetch_add(1, std::memory_order_acq_rel) + 1;
                auto observed = maximum.load(std::memory_order_acquire);
                while (current > observed && !maximum.compare_exchange_weak(
                                                 observed, current, std::memory_order_acq_rel)) {
                }
                std::this_thread::sleep_for(std::chrono::milliseconds(2));
                active.fetch_sub(1, std::memory_order_acq_rel);
            },
            std::chrono::seconds(5)));
    }

    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_EQ(maximum.load(std::memory_order_acquire), 1);
}

TEST(RuntimeLifecycleExecutorTest, StopRejectsNewLifecycleTasks) {
    RuntimeLifecycleExecutor executor;
    executor.requestStop();
    EXPECT_FALSE(executor.submit([] {}, std::chrono::seconds(5)));
    EXPECT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
}

TEST(RuntimeLifecycleExecutorTest, CoalescesLatestStateTaskByKey) {
    RuntimeLifecycleExecutor executor;
    std::atomic<bool> blockerStarted{false};
    std::atomic<bool> releaseBlocker{false};
    std::atomic<int> executions{0};
    std::atomic<int> value{0};

    ASSERT_TRUE(executor.submit(
        [&] {
            blockerStarted.store(true, std::memory_order_release);
            while (!releaseBlocker.load(std::memory_order_acquire)) std::this_thread::yield();
        },
        std::chrono::seconds(5)));
    if (!waitForFlag(blockerStarted, std::chrono::seconds(1))) {
        releaseBlocker.store(true, std::memory_order_release);
        FAIL() << "Lifecycle worker did not start the blocker task.";
    }

    ASSERT_EQ(executor.submitState(
                  "track/device/parameter/7",
                  [&] {
                      executions.fetch_add(1, std::memory_order_acq_rel);
                      value.store(1, std::memory_order_release);
                  },
                  std::chrono::seconds(5)),
              RuntimeLifecycleExecutor::StateSubmitResult::accepted);
    ASSERT_EQ(executor.submitState(
                  "track/device/parameter/7",
                  [&] {
                      executions.fetch_add(1, std::memory_order_acq_rel);
                      value.store(2, std::memory_order_release);
                  },
                  std::chrono::seconds(5)),
              RuntimeLifecycleExecutor::StateSubmitResult::coalesced);
    releaseBlocker.store(true, std::memory_order_release);

    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_EQ(executions.load(std::memory_order_acquire), 1);
    EXPECT_EQ(value.load(std::memory_order_acquire), 2);
}

TEST(RuntimeLifecycleExecutorTest, DropsOldestStateWhenCapacityIsExceeded) {
    RuntimeLifecycleExecutor executor;
    std::atomic<bool> blockerStarted{false};
    std::atomic<bool> releaseBlocker{false};
    std::atomic<int> newestValue{0};

    ASSERT_TRUE(executor.submit(
        [&] {
            blockerStarted.store(true, std::memory_order_release);
            while (!releaseBlocker.load(std::memory_order_acquire)) std::this_thread::yield();
        },
        std::chrono::seconds(5)));
    if (!waitForFlag(blockerStarted, std::chrono::seconds(1))) {
        releaseBlocker.store(true, std::memory_order_release);
        FAIL() << "Lifecycle worker did not start the blocker task.";
    }

    for (int index = 0; index < 256; ++index) {
        EXPECT_EQ(executor.submitState(
                      "state-" + std::to_string(index),
                      [&, index] { newestValue.store(index, std::memory_order_release); },
                      std::chrono::seconds(5)),
                  RuntimeLifecycleExecutor::StateSubmitResult::accepted);
    }
    EXPECT_EQ(executor.submitState(
                  "state-newest", [&] { newestValue.store(999, std::memory_order_release); },
                  std::chrono::seconds(5)),
              RuntimeLifecycleExecutor::StateSubmitResult::droppedCapacity);

    releaseBlocker.store(true, std::memory_order_release);
    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_EQ(newestValue.load(std::memory_order_acquire), 999);
}

TEST(RuntimeLifecycleExecutorTest, FiresTheTimeoutHandlerAndKeepsExecutingTasks) {
    RuntimeLifecycleExecutor executor;
    std::atomic<int> timeouts{0};
    executor.setTimeoutHandler([&] { timeouts.fetch_add(1, std::memory_order_acq_rel); });
    std::atomic<bool> blockerStarted{false};
    std::atomic<bool> releaseBlocker{false};
    std::atomic<int> laterRuns{0};

    ASSERT_TRUE(executor.submit(
        [&] {
            blockerStarted.store(true, std::memory_order_release);
            while (!releaseBlocker.load(std::memory_order_acquire))
                std::this_thread::sleep_for(std::chrono::milliseconds(1));
        },
        std::chrono::milliseconds(50)));
    if (!waitForFlag(blockerStarted, std::chrono::seconds(1))) {
        releaseBlocker.store(true, std::memory_order_release);
        FAIL() << "Lifecycle worker did not start the blocker task.";
    }

    std::this_thread::sleep_for(std::chrono::milliseconds(250));
    EXPECT_EQ(timeouts.load(std::memory_order_acquire), 1);

    releaseBlocker.store(true, std::memory_order_release);
    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    ASSERT_TRUE(executor.submit([&] { laterRuns.store(7, std::memory_order_release); },
                                std::chrono::seconds(5)));
    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_EQ(laterRuns.load(std::memory_order_acquire), 7);
    EXPECT_EQ(timeouts.load(std::memory_order_acquire), 1);
}

TEST(RuntimeLifecycleExecutorTest, LoadLifetimeIsOwnedByTheHostAndShutdownRemainsObservable) {
    RuntimeLifecycleExecutor executor;
    std::atomic<int> timeouts{0};
    std::atomic<bool> started{false}, release{false};
    executor.setTimeoutHandler([&] { ++timeouts; });
    ASSERT_TRUE(executor.submitLoad([&] {
        started.store(true);
        while (!release.load()) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }));
    EXPECT_TRUE(waitForFlag(started, std::chrono::seconds(1)));
    EXPECT_FALSE(executor.waitForIdle(std::chrono::milliseconds(100)));
    executor.requestStop();
    EXPECT_FALSE(executor.submitLoad([] {}));
    release.store(true);
    EXPECT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
    EXPECT_EQ(timeouts.load(), 0);
}

TEST(RuntimeLifecycleExecutorTest, RunsGraphLoadsOnTheWorkerInsteadOfTheOwnerDispatcher) {
    // Arrange
    std::atomic<int> dispatches{0};
    std::atomic<bool> ran{false};
    std::thread::id executionThread;
    RuntimeLifecycleExecutor executor([&](RuntimeLifecycleExecutor::Task task) {
        dispatches.fetch_add(1, std::memory_order_acq_rel);
        task();
    });

    // Act
    ASSERT_TRUE(executor.submitLoad([&] {
        executionThread = std::this_thread::get_id();
        ran.store(true, std::memory_order_release);
    }));
    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));

    // Assert: the load owns its steps and must not occupy the owner thread for
    // its whole duration.
    EXPECT_TRUE(ran.load(std::memory_order_acquire));
    EXPECT_EQ(dispatches.load(std::memory_order_acquire), 0);
    EXPECT_NE(executionThread, std::this_thread::get_id());
}

TEST(RuntimeLifecycleExecutorTest, SignalsShutdownOnceForCancellation) {
    // Arrange
    RuntimeLifecycleExecutor executor;
    std::atomic<int> stops{0};
    executor.setStopHandler([&] { stops.fetch_add(1, std::memory_order_acq_rel); });

    // Act
    executor.requestStop();
    executor.requestStop();

    // Assert
    EXPECT_EQ(stops.load(std::memory_order_acquire), 1);
}

TEST(RuntimeLifecycleExecutorTest, DoesNotWatchdogMediaLengthBoundWorkWhileProgressing) {
    RuntimeLifecycleExecutor executor;
    std::atomic<int> timeouts{0};
    executor.setTimeoutHandler([&] { timeouts.fetch_add(1, std::memory_order_acq_rel); });

    ASSERT_TRUE(executor.submitWithProgress(
        [&] {
            for (int block = 0; block < 6; ++block) {
                std::this_thread::sleep_for(std::chrono::milliseconds(100));
                executor.reportProgress();
            }
        },
        std::chrono::milliseconds(500)));
    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(2)));
    EXPECT_EQ(timeouts.load(std::memory_order_acquire), 0);
}

TEST(RuntimeLifecycleExecutorTest, WatchdogsProgressAwareWorkWhenProgressStops) {
    RuntimeLifecycleExecutor executor;
    std::atomic<int> timeouts{0};
    executor.setTimeoutHandler([&] { timeouts.fetch_add(1, std::memory_order_acq_rel); });
    std::atomic<bool> blockerStarted{false};
    std::atomic<bool> releaseBlocker{false};

    ASSERT_TRUE(executor.submitWithProgress(
        [&] {
            blockerStarted.store(true, std::memory_order_release);
            while (!releaseBlocker.load(std::memory_order_acquire))
                std::this_thread::sleep_for(std::chrono::milliseconds(1));
        },
        std::chrono::milliseconds(50)));
    ASSERT_TRUE(waitForFlag(blockerStarted, std::chrono::seconds(1)));

    std::this_thread::sleep_for(std::chrono::milliseconds(250));
    EXPECT_EQ(timeouts.load(std::memory_order_acquire), 1);

    releaseBlocker.store(true, std::memory_order_release);
    ASSERT_TRUE(executor.waitForIdle(std::chrono::seconds(1)));
}

}  // namespace riffra
