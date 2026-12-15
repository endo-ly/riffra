#include "CrashBreadcrumb.h"

#include <algorithm>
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

constexpr int kExclusiveClaimAttempts = 64;

CrashBreadcrumb processBreadcrumb;
std::atomic<CrashBreadcrumb*> installedBreadcrumb{nullptr};

}  // namespace

std::string encodeCrashBreadcrumb(const CrashBreadcrumbInfo& info) {
    auto* object = new juce::DynamicObject();
    if (!info.deviceId.empty()) object->setProperty("deviceId", juce::String(info.deviceId));
    if (!info.pluginPath.empty()) object->setProperty("pluginPath", juce::String(info.pluginPath));
    if (!info.pluginName.empty()) object->setProperty("pluginName", juce::String(info.pluginName));
    if (!info.stage.empty()) object->setProperty("stage", juce::String(info.stage));
    return juce::JSON::toString(juce::var(object), true).toStdString();
}

CrashBreadcrumb::~CrashBreadcrumb() { uninstall(); }

bool CrashBreadcrumb::install(const juce::String& path) {
    releaseMapping();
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
    for (auto& slot : slots) slot.length = 0;
    copying.store(false, std::memory_order_relaxed);
    owner.store(0, std::memory_order_relaxed);
    clear();
    return true;
}

void CrashBreadcrumb::releaseMapping() noexcept {
    if (buffer == nullptr) return;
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
    recordLength = 0;
    owner.store(0, std::memory_order_relaxed);
}

void CrashBreadcrumb::clear() noexcept {
    if (buffer == nullptr) return;
    if (copying.exchange(true, std::memory_order_acquire)) return;
    std::memset(buffer, 0, kBufferBytes);
    recordLength = 0;
    owner.store(0, std::memory_order_relaxed);
    copying.store(false, std::memory_order_release);
}

void CrashBreadcrumb::uninstall() noexcept {
    if (buffer == nullptr) return;
    clear();
    releaseMapping();
}

CrashBreadcrumb::Slot& CrashBreadcrumb::slotForThisThread() noexcept {
    static std::atomic<std::size_t> nextSlot{0};
    thread_local const std::size_t index =
        nextSlot.fetch_add(1, std::memory_order_relaxed) % kSlotCount;
    return slots[index];
}

bool CrashBreadcrumb::publish(const std::uintptr_t token, const Slot& slot,
                              const bool exclusive) noexcept {
    if (buffer == nullptr) return false;
    auto acquired = !copying.exchange(true, std::memory_order_acquire);
    for (int attempt = 1; exclusive && !acquired && attempt < kExclusiveClaimAttempts; ++attempt) {
        std::this_thread::yield();
        acquired = !copying.exchange(true, std::memory_order_acquire);
    }
    if (!acquired) return false;
    owner.store(token, std::memory_order_relaxed);
    writeRecord(slot);
    copying.store(false, std::memory_order_release);
    return true;
}

bool CrashBreadcrumb::begin(const std::string_view payload, const std::uintptr_t token,
                            const bool exclusive) noexcept {
    if (buffer == nullptr) return false;
    auto& slot = slotForThisThread();
    slot.length = payload.size() < kBufferBytes ? payload.size() : 0;
    if (slot.length > 0) std::memcpy(slot.payload.data(), payload.data(), slot.length);
    return publish(token, slot, exclusive);
}

void CrashBreadcrumb::update(const std::uintptr_t token, const std::string_view payload) noexcept {
    if (buffer == nullptr || owner.load(std::memory_order_relaxed) != token) return;
    auto& slot = slotForThisThread();
    slot.length = payload.size() < kBufferBytes ? payload.size() : 0;
    if (slot.length > 0) std::memcpy(slot.payload.data(), payload.data(), slot.length);
    (void)publish(token, slot, true);
}

void CrashBreadcrumb::end(const std::uintptr_t token, const bool exclusive) noexcept {
    if (buffer == nullptr) return;
    auto& slot = slotForThisThread();
    slot.length = 0;
    if (owner.load(std::memory_order_relaxed) != token) return;
    if (copying.exchange(true, std::memory_order_acquire)) return;
    if (owner.load(std::memory_order_relaxed) == token) {
        std::memset(buffer, 0, recordLength);
        recordLength = 0;
        owner.store(0, std::memory_order_relaxed);
    }
    copying.store(false, std::memory_order_release);
}

void CrashBreadcrumb::writeRecord(const Slot& slot) noexcept {
    const auto length = std::min(slot.length, kBufferBytes);
    std::memcpy(buffer, slot.payload.data(), length);
    if (recordLength > length) std::memset(buffer + length, 0, recordLength - length);
    recordLength = length;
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
    processBreadcrumb.clear();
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
