#pragma once

#include <JuceHeader.h>

#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <functional>
#include <iostream>
#include <limits>
#include <optional>
#include <system_error>
#include <thread>
#include <utility>

#if JUCE_WINDOWS
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <poll.h>
#include <signal.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace riffra {

inline bool requestPipeClosed() noexcept {
#if JUCE_WINDOWS
    const auto input = GetStdHandle(STD_INPUT_HANDLE);
    if (GetFileType(input) != FILE_TYPE_PIPE) return false;
    return PeekNamedPipe(input, nullptr, 0, nullptr, nullptr, nullptr) == 0;
#else
    // poll(2) reports readiness for regular files too, and standard input is often redirected
    // from a file; only a pipe or socket reports its peer's close this way.
    struct stat input{};
    if (::fstat(STDIN_FILENO, &input) != 0) return false;
    if (!S_ISFIFO(input.st_mode) && !S_ISSOCK(input.st_mode)) return false;
    pollfd descriptor{STDIN_FILENO, POLLIN, 0};
    if (::poll(&descriptor, 1, 0) <= 0) return false;
    if ((descriptor.revents & (POLLHUP | POLLERR)) != 0) return true;
    if ((descriptor.revents & POLLIN) == 0) return false;
    // Readable at EOF reports POLLIN with no bytes; one byte of unexpected data is not a close.
    char byte = 0;
    return ::read(STDIN_FILENO, &byte, 1) == 0;
#endif
}

inline bool parentProcessIsAlive(const std::uint32_t parentPid) noexcept {
#if JUCE_WINDOWS
    const auto process = OpenProcess(SYNCHRONIZE, FALSE, static_cast<DWORD>(parentPid));
    if (process == nullptr) return false;
    const auto result = WaitForSingleObject(process, 0);
    CloseHandle(process);
    return result == WAIT_TIMEOUT;
#else
    return ::getppid() == static_cast<pid_t>(parentPid) &&
           ::kill(static_cast<pid_t>(parentPid), 0) == 0;
#endif
}

inline bool extractParentPidOption(juce::StringArray& arguments,
                                   std::optional<std::uint32_t>& parentPid, juce::String& error) {
    for (int index = 0; index < arguments.size();) {
        if (arguments[index] != "--parent-pid") {
            ++index;
            continue;
        }
        if (index + 1 >= arguments.size()) {
            error = "--parent-pid requires a value.";
            return false;
        }
        const auto parsed = arguments[index + 1].getLargeIntValue();
        if (parsed <= 0 || parsed > std::numeric_limits<std::uint32_t>::max()) {
            error = "--parent-pid must be a positive process id.";
            return false;
        }
        if (parentPid.has_value()) {
            error = "--parent-pid may be specified once.";
            return false;
        }
        parentPid = static_cast<std::uint32_t>(parsed);
        arguments.removeRange(index, 2);
    }
    return true;
}

template <typename Body>
inline void startDetachedWatcher(Body&& body) noexcept {
    try {
        std::thread(std::forward<Body>(body)).detach();
    } catch (const std::system_error& error) {
        std::cerr << "sidecar watchdog could not start: " << error.what() << '\n';
    }
}

inline void exitWhenParentStops(const std::uint32_t parentPid) noexcept {
    startDetachedWatcher([parentPid] {
        while (true) {
            std::this_thread::sleep_for(std::chrono::milliseconds(250));
            if (!parentProcessIsAlive(parentPid)) std::_Exit(0);
        }
    });
}

inline void exitWhenRequestPipeCloses() noexcept {
    startDetachedWatcher([] {
        while (true) {
            std::this_thread::sleep_for(std::chrono::milliseconds(25));
            if (requestPipeClosed()) std::_Exit(0);
        }
    });
}

class RequestPipeWatcher final : private juce::Timer {
public:
    explicit RequestPipeWatcher(std::function<void()> onClosed) : callback(std::move(onClosed)) {
        startTimer(25);
    }

    ~RequestPipeWatcher() override { stopTimer(); }

    RequestPipeWatcher(const RequestPipeWatcher&) = delete;
    RequestPipeWatcher& operator=(const RequestPipeWatcher&) = delete;

private:
    void timerCallback() override {
        if (!requestPipeClosed()) return;
        stopTimer();
        callback();
    }

    std::function<void()> callback;
};

}  // namespace riffra
