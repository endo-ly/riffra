#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <mutex>
#include <thread>

#include "contract/SidecarMessages.h"
#include "timeline/RealtimeFrame.h"

namespace riffra {

class OutputTap;
class ProtocolOutput;
class TimelineEngine;

/// Streams the output tap as protocol blocks while a listener is attached.
class OutputTapPublisher final {
public:
    struct Timing final {
        std::chrono::milliseconds pollInterval{5};
        std::chrono::milliseconds idleSilenceLimit{1'000};
        double blockSeconds = 0.02;
    };
    using FrameSource = std::function<RealtimeFrame()>;
    using BlockSink = std::function<void(const OutputBlockSpec&)>;

    OutputTapPublisher(OutputTap& tap, TimelineEngine& timeline, ProtocolOutput& protocolOutput);
    OutputTapPublisher(OutputTap& tap, FrameSource frameSource, BlockSink blockSink,
                       Timing timing = {});
    ~OutputTapPublisher();

    OutputTapPublisher(const OutputTapPublisher&) = delete;
    OutputTapPublisher& operator=(const OutputTapPublisher&) = delete;

    // Control side.
    void open(bool silenceDevice, std::uint64_t listenerGeneration);
    void close();

private:
    void run();

    OutputTap& tap;
    FrameSource frameSource;
    BlockSink blockSink;
    Timing timing;
    std::mutex mutex;
    std::condition_variable wake;
    std::thread reader;
    bool stopRequested = false;
    std::atomic<std::uint64_t> listenerGeneration{0};
};

}  // namespace riffra
