#pragma once

#include <JuceHeader.h>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>

namespace riffra {

/// One plugin boundary recorded before the native engine executes third-party code.
struct CrashBreadcrumbInfo final {
    std::string deviceId;
    std::string pluginPath;
    std::string pluginName;
    std::string stage;
};

/// Encodes one boundary as the camelCase JSON object the Host reads after an unexpected exit.
[[nodiscard]] std::string encodeCrashBreadcrumb(const CrashBreadcrumbInfo& info);

/// Fixed-size memory-mapped record of the plugin boundary that is currently executing.
///
/// The record is a shared file mapping, so a hardware fault inside plugin code
/// (access violation or SIGSEGV) leaves whatever was written to the mapped
/// buffer in the file even though the crashing thread never returns. The file
/// is only written by copying a pre-encoded payload, never by formatting JSON
/// on the audio thread.
class CrashBreadcrumb final {
public:
    /// Record capacity shared with the Host. Longer payloads are dropped.
    static constexpr std::size_t kBufferBytes = 4096;

    CrashBreadcrumb() = default;
    ~CrashBreadcrumb();

    CrashBreadcrumb(const CrashBreadcrumb&) = delete;
    CrashBreadcrumb& operator=(const CrashBreadcrumb&) = delete;

    /// Creates, sizes, zero-fills, and maps path. Control thread only.
    [[nodiscard]] bool install(const juce::String& path);
    /// Clears and releases the mapping. Control thread only.
    void uninstall() noexcept;

    /// Claims the record and writes payload for the scope identified by token.
    ///
    /// The audio thread begins non-exclusive scopes, so a concurrently claimed
    /// record is skipped rather than waited for. Exclusive scopes (plugin load
    /// and state restore on the control thread) keep the claim for their whole
    /// duration so audio processing cannot overwrite the loading plugin.
    [[nodiscard]] bool begin(std::string_view payload, std::uintptr_t token,
                             bool exclusive) noexcept;
    /// Replaces the payload of a claimed exclusive scope. Control thread only.
    void update(std::uintptr_t token, std::string_view payload) noexcept;
    /// Releases a claimed scope, clearing the record when it still belongs to token.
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
    std::atomic_flag writer{};
    std::atomic<std::uintptr_t> owner{0};
};

/// The installed process-wide record, or nullptr when no file was configured.
[[nodiscard]] CrashBreadcrumb* activeCrashBreadcrumb() noexcept;

/// Maps path as the process-wide record. The Host removes the file before each
/// sidecar start, so install() creates it.
[[nodiscard]] bool installCrashBreadcrumb(const juce::String& path);

/// Clears and releases the process-wide record. Control thread only.
void shutdownCrashBreadcrumb() noexcept;

/// Records one plugin boundary for the lifetime of the scope.
class ScopedCrashBreadcrumb final {
public:
    /// Exclusive scopes hold the record against audio writes for their whole lifetime.
    ScopedCrashBreadcrumb(std::string_view payload, bool exclusive) noexcept;
    ~ScopedCrashBreadcrumb();

    ScopedCrashBreadcrumb(const ScopedCrashBreadcrumb&) = delete;
    ScopedCrashBreadcrumb& operator=(const ScopedCrashBreadcrumb&) = delete;

    /// Replaces the recorded payload of a claimed exclusive scope.
    void update(std::string_view payload) noexcept;

private:
    CrashBreadcrumb* writer = nullptr;
    bool exclusive = false;
    bool claimed = false;
};

}  // namespace riffra
