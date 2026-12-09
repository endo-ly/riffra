#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>

namespace riffra {

struct CrashBreadcrumbInfo final {
    std::string deviceId;
    std::string pluginPath;
    std::string pluginName;
    std::string stage;
};

[[nodiscard]] std::string encodeCrashBreadcrumb(const CrashBreadcrumbInfo& info);

/// Shared memory-mapped record of the currently executing plugin boundary.
class CrashBreadcrumb final {
public:
    static constexpr std::size_t kBufferBytes = 4096;

    CrashBreadcrumb() = default;
    ~CrashBreadcrumb();

    CrashBreadcrumb(const CrashBreadcrumb&) = delete;
    CrashBreadcrumb& operator=(const CrashBreadcrumb&) = delete;

    [[nodiscard]] bool install(const juce::String& path);
    void uninstall() noexcept;

    [[nodiscard]] bool begin(std::string_view payload, std::uintptr_t token,
                             bool exclusive) noexcept;
    void update(std::uintptr_t token, std::string_view payload) noexcept;
    void end(std::uintptr_t token, bool exclusive) noexcept;

private:
    void writeLocked(std::string_view payload) noexcept;

#if JUCE_WINDOWS
    void* fileHandle = nullptr;
    void* mappingHandle = nullptr;
#else
    int fileDescriptor = -1;
#endif
    std::byte* buffer = nullptr;
    /// Bytes of `buffer` that hold the current payload; the rest is zero.
    std::size_t lastWrittenLength = 0;
    std::atomic_flag writer{};
    std::atomic<std::uintptr_t> owner{0};
};

[[nodiscard]] CrashBreadcrumb* activeCrashBreadcrumb() noexcept;
[[nodiscard]] bool installCrashBreadcrumb(const juce::String& path);
void shutdownCrashBreadcrumb() noexcept;

class ScopedCrashBreadcrumb final {
public:
    ScopedCrashBreadcrumb(std::string_view payload, bool exclusive) noexcept;
    ~ScopedCrashBreadcrumb();

    ScopedCrashBreadcrumb(const ScopedCrashBreadcrumb&) = delete;
    ScopedCrashBreadcrumb& operator=(const ScopedCrashBreadcrumb&) = delete;

    void update(std::string_view payload) noexcept;

private:
    CrashBreadcrumb* writer = nullptr;
    bool exclusive = false;
    bool claimed = false;
};

}  // namespace riffra
