#pragma once

#include <atomic>
namespace riffra {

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
