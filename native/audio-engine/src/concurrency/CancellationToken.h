#pragma once

#include <atomic>
namespace riffra {

/// Cooperative cancellation observed between plugin lifecycle steps.
///
/// A step that is already executing cannot be interrupted safely; the token
/// is checked before and after every step so an in-flight preparation stops
/// at the next boundary without touching the committed graph.
class CancellationToken final {
public:
    void cancel() noexcept { cancelledFlag.store(true, std::memory_order_release); }

    [[nodiscard]] bool cancelled() const noexcept {
        return cancelledFlag.load(std::memory_order_acquire);
    }

private:
    std::atomic<bool> cancelledFlag{false};
};

}  // namespace riffra
