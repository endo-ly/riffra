#include "CrashBreadcrumb.h"

#include <cstring>
#include <thread>

#if JUCE_WINDOWS
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <fcntl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace riffra {
namespace {

void appendJsonField(std::string& json, bool& first, const char* name,
                     const std::string_view value) {
    if (value.empty()) return;
    if (!first) json += ',';
    first = false;
    json += '"';
    json += name;
    json += "\":\"";
    for (const auto character : value) {
        const auto byte = static_cast<unsigned char>(character);
        switch (byte) {
            case '"':
                json += "\\\"";
                break;
            case '\\':
                json += "\\\\";
                break;
            case '\b':
                json += "\\b";
                break;
            case '\f':
                json += "\\f";
                break;
            case '\n':
                json += "\\n";
                break;
            case '\r':
                json += "\\r";
                break;
            case '\t':
                json += "\\t";
                break;
            default:
                if (byte < 0x20) {
                    static constexpr char kHex[] = "0123456789abcdef";
                    json += "\\u00";
                    json += kHex[byte >> 4];
                    json += kHex[byte & 0x0f];
                } else {
                    json += static_cast<char>(byte);
                }
                break;
        }
    }
    json += '"';
}

/// Control-thread claim attempts; audio writers hold the record for one bounded copy.
constexpr int kExclusiveClaimAttempts = 64;

CrashBreadcrumb processBreadcrumb;
std::atomic<CrashBreadcrumb*> installedBreadcrumb{nullptr};

}  // namespace

std::string encodeCrashBreadcrumb(const CrashBreadcrumbInfo& info) {
    std::string json = "{";
    auto first = true;
    appendJsonField(json, first, "deviceId", info.deviceId);
    appendJsonField(json, first, "pluginPath", info.pluginPath);
    appendJsonField(json, first, "pluginName", info.pluginName);
    appendJsonField(json, first, "stage", info.stage);
    json += '}';
    return json;
}

CrashBreadcrumb::~CrashBreadcrumb() { uninstall(); }

bool CrashBreadcrumb::install(const juce::String& path) {
    uninstall();
    if (path.isEmpty()) return false;
    const juce::File file(path);
    file.getParentDirectory().createDirectory();
    const auto fullPath = file.getFullPathName();
#if JUCE_WINDOWS
    const auto handle = CreateFileW(fullPath.toWideCharPointer(), GENERIC_READ | GENERIC_WRITE,
                                    FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_ALWAYS,
                                    FILE_ATTRIBUTE_NORMAL, nullptr);
    if (handle == INVALID_HANDLE_VALUE) return false;
    LARGE_INTEGER size{};
    size.QuadPart = static_cast<LONGLONG>(kBufferBytes);
    if (!SetFilePointerEx(handle, size, nullptr, FILE_BEGIN) || !SetEndOfFile(handle)) {
        CloseHandle(handle);
        return false;
    }
    const auto mapping = CreateFileMappingW(handle, nullptr, PAGE_READWRITE, 0,
                                            static_cast<DWORD>(kBufferBytes), nullptr);
    if (mapping == nullptr) {
        CloseHandle(handle);
        return false;
    }
    auto* view =
        static_cast<std::byte*>(MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, kBufferBytes));
    if (view == nullptr) {
        CloseHandle(mapping);
        CloseHandle(handle);
        return false;
    }
    fileHandle = handle;
    mappingHandle = mapping;
    buffer = view;
#else
    const auto descriptor = ::open(fullPath.toRawUTF8(), O_RDWR | O_CREAT, 0600);
    if (descriptor < 0) return false;
    if (::ftruncate(descriptor, static_cast<off_t>(kBufferBytes)) != 0) {
        ::close(descriptor);
        return false;
    }
    auto* view = ::mmap(nullptr, kBufferBytes, PROT_READ | PROT_WRITE, MAP_SHARED, descriptor, 0);
    if (view == MAP_FAILED) {
        ::close(descriptor);
        return false;
    }
    fileDescriptor = descriptor;
    buffer = static_cast<std::byte*>(view);
#endif
    std::memset(buffer, 0, kBufferBytes);
    owner.store(0, std::memory_order_relaxed);
    return true;
}

void CrashBreadcrumb::uninstall() noexcept {
    if (buffer == nullptr) return;
    std::memset(buffer, 0, kBufferBytes);
#if JUCE_WINDOWS
    UnmapViewOfFile(buffer);
    if (mappingHandle != nullptr) CloseHandle(static_cast<HANDLE>(mappingHandle));
    if (fileHandle != nullptr) CloseHandle(static_cast<HANDLE>(fileHandle));
    mappingHandle = nullptr;
    fileHandle = nullptr;
#else
    ::munmap(buffer, kBufferBytes);
    if (fileDescriptor >= 0) ::close(fileDescriptor);
    fileDescriptor = -1;
#endif
    buffer = nullptr;
}

bool CrashBreadcrumb::begin(const std::string_view payload, const std::uintptr_t token,
                            const bool exclusive) noexcept {
    if (buffer == nullptr) return false;
    auto acquired = !writer.test_and_set(std::memory_order_acquire);
    for (int attempt = 1; exclusive && !acquired && attempt < kExclusiveClaimAttempts; ++attempt) {
        std::this_thread::yield();
        acquired = !writer.test_and_set(std::memory_order_acquire);
    }
    if (!acquired) return false;
    owner.store(token, std::memory_order_relaxed);
    writeLocked(payload);
    if (!exclusive) writer.clear(std::memory_order_release);
    return true;
}

void CrashBreadcrumb::update(const std::uintptr_t token, const std::string_view payload) noexcept {
    if (buffer == nullptr || owner.load(std::memory_order_relaxed) != token) return;
    writeLocked(payload);
}

void CrashBreadcrumb::end(const std::uintptr_t token, const bool exclusive) noexcept {
    if (buffer == nullptr) return;
    if (!exclusive) {
        if (writer.test_and_set(std::memory_order_acquire)) return;
        if (owner.load(std::memory_order_relaxed) == token) {
            std::memset(buffer, 0, kBufferBytes);
            owner.store(0, std::memory_order_relaxed);
        }
        writer.clear(std::memory_order_release);
        return;
    }
    if (owner.load(std::memory_order_relaxed) == token) {
        std::memset(buffer, 0, kBufferBytes);
        owner.store(0, std::memory_order_relaxed);
    }
    writer.clear(std::memory_order_release);
}

void CrashBreadcrumb::writeLocked(const std::string_view payload) noexcept {
    if (payload.size() >= kBufferBytes) {
        std::memset(buffer, 0, kBufferBytes);
        return;
    }
    std::memcpy(buffer, payload.data(), payload.size());
    std::memset(buffer + payload.size(), 0, kBufferBytes - payload.size());
}

CrashBreadcrumb* activeCrashBreadcrumb() noexcept {
    return installedBreadcrumb.load(std::memory_order_acquire);
}

bool installCrashBreadcrumb(const juce::String& path) {
    if (!processBreadcrumb.install(path)) {
        installedBreadcrumb.store(nullptr, std::memory_order_release);
        return false;
    }
    installedBreadcrumb.store(&processBreadcrumb, std::memory_order_release);
    return true;
}

void shutdownCrashBreadcrumb() noexcept {
    installedBreadcrumb.store(nullptr, std::memory_order_release);
    processBreadcrumb.uninstall();
}

ScopedCrashBreadcrumb::ScopedCrashBreadcrumb(const std::string_view payload,
                                             const bool exclusive) noexcept
    : writer(activeCrashBreadcrumb()), exclusive(exclusive) {
    if (writer != nullptr)
        claimed = writer->begin(payload, reinterpret_cast<std::uintptr_t>(this), exclusive);
}

ScopedCrashBreadcrumb::~ScopedCrashBreadcrumb() {
    if (writer != nullptr && claimed)
        writer->end(reinterpret_cast<std::uintptr_t>(this), exclusive);
}

void ScopedCrashBreadcrumb::update(const std::string_view payload) noexcept {
    if (writer != nullptr && claimed && exclusive)
        writer->update(reinterpret_cast<std::uintptr_t>(this), payload);
}

}  // namespace riffra
