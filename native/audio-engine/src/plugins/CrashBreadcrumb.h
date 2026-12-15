#pragma once

#include <JuceHeader.h>

#include <array>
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
///
/// Writers own a fixed thread-local slot and publish it to the single mapped
/// record through a try-acquire copy, so no writer waits for another one. The
/// mapping stays alive until the process exits; shutdown only clears it.
class CrashBreadcrumb final {
public:
    static constexpr std::size_t kBufferBytes = 4096;
    static constexpr std::size_t kSlotCount = 32;

    CrashBreadcrumb() = default;
    ~CrashBreadcrumb();

    CrashBreadcrumb(const CrashBreadcrumb&) = delete;
    CrashBreadcrumb& operator=(const CrashBreadcrumb&) = delete;

    [[nodiscard]] bool install(const juce::String& path);
    /// Clears the record without releasing the mapping.
    void clear() noexcept;
    /// Releases the mapping. Only install and process teardown call it.
    void uninstall() noexcept;

    [[nodiscard]] bool begin(std::string_view payload, std::uintptr_t token,
                             bool exclusive) noexcept;
    void update(std::uintptr_t token, std::string_view payload) noexcept;
    void end(std::uintptr_t token, bool exclusive) noexcept;

private:
    struct Slot final {
        std::array<char, kBufferBytes> payload{};
        std::size_t length = 0;
    };

    [[nodiscard]] Slot& slotForThisThread() noexcept;
    bool publish(std::uintptr_t token, const Slot& slot, bool exclusive) noexcept;
    void writeRecord(const Slot& slot) noexcept;
    void releaseMapping() noexcept;

#if JUCE_WINDOWS
    void* fileHandle = nullptr;
    void* mappingHandle = nullptr;
#else
    int fileDescriptor = -1;
#endif
    std::byte* buffer = nullptr;
    /// Bytes of `buffer` that hold the current payload; the rest is zero.
    std::size_t recordLength = 0;
    std::array<Slot, kSlotCount> slots{};
    std::atomic<bool> copying{false};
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
