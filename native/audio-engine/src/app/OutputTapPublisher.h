#pragma once

#include <condition_variable>
#include <mutex>
#include <thread>

namespace riffra {

class OutputTap;
class ProtocolOutput;
class TimelineEngine;

/// Streams the output tap as protocol blocks while a listener is attached.
class OutputTapPublisher final {
public:
    OutputTapPublisher(OutputTap& tap, TimelineEngine& timeline, ProtocolOutput& protocolOutput);
    ~OutputTapPublisher();

    OutputTapPublisher(const OutputTapPublisher&) = delete;
    OutputTapPublisher& operator=(const OutputTapPublisher&) = delete;

    // Control side.
    void open(bool silenceDevice);
    void close();

private:
    void run();

    OutputTap& tap;
    TimelineEngine& timeline;
    ProtocolOutput& protocolOutput;
    std::mutex mutex;
    std::condition_variable wake;
    std::thread reader;
    bool stopRequested = false;
};

}  // namespace riffra
