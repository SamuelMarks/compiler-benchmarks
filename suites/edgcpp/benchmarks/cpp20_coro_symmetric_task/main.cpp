#include <coroutine>
#include <cstdint>
#include <cstdio>

namespace {

struct PingTask {
    struct promise_type {
        std::coroutine_handle<> partner = std::noop_coroutine();

        PingTask get_return_object() {
            return PingTask{std::coroutine_handle<promise_type>::from_promise(*this)};
        }

        std::suspend_always initial_suspend() noexcept {
            return {};
        }

        std::suspend_always final_suspend() noexcept {
            return {};
        }

        void return_void() noexcept {}
        void unhandled_exception() {}
    };

    std::coroutine_handle<promise_type> handle;

    explicit PingTask(std::coroutine_handle<promise_type> h) : handle(h) {}
    PingTask(const PingTask &) = delete;
    PingTask &operator=(const PingTask &) = delete;

    ~PingTask() {
        if (handle) {
            handle.destroy();
        }
    }
};

struct TransferAwaiter {
    std::coroutine_handle<> next_coro;

    bool await_ready() const noexcept {
        return false;
    }

    std::coroutine_handle<> await_suspend(std::coroutine_handle<>) const noexcept {
        return next_coro;
    }

    void await_resume() const noexcept {}
};

PingTask run_worker(std::uint64_t *acc, std::uint64_t delta, std::uint32_t hops, PingTask::promise_type **self_slot) {
    for (std::uint32_t i = 0U; i < hops; ++i) {
        *acc += delta;
        co_await TransferAwaiter{(*self_slot)->partner};
    }
}

} // namespace

int main(int argc, char **argv) {
    (void)argv;
    std::uint32_t hops = (argc >= 1) ? 500000U : 0U;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ volatile("" : "+r"(hops) : : "memory");
#endif

    std::uint64_t acc = 0ULL;
    PingTask::promise_type *p_a = nullptr;
    PingTask::promise_type *p_b = nullptr;

    PingTask task_a = run_worker(&acc, 1ULL, hops, &p_a);
    PingTask task_b = run_worker(&acc, 2ULL, hops, &p_b);
    p_a = &task_a.handle.promise();
    p_b = &task_b.handle.promise();
    p_a->partner = task_b.handle;
    p_b->partner = task_a.handle;

    task_a.handle.resume();
    if (!task_b.handle.done()) {
        task_b.handle.resume();
    }

    std::printf("%llu\n", static_cast<unsigned long long>(acc));
    return (acc == 1500000ULL) ? 0 : 1;
}
