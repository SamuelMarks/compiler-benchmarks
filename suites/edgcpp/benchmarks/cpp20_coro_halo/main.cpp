#include <coroutine>
#include <cstddef>
#include <cstdint>
#include <cstdio>

namespace {

struct MiniGen {
    struct promise_type {
        std::uint64_t current = 0ULL;

        MiniGen get_return_object() {
            return MiniGen{std::coroutine_handle<promise_type>::from_promise(*this)};
        }

        std::suspend_always initial_suspend() noexcept {
            return {};
        }

        std::suspend_always final_suspend() noexcept {
            return {};
        }

        std::suspend_always yield_value(std::uint64_t v) noexcept {
            current = v;
            return {};
        }

        void return_void() noexcept {}
        void unhandled_exception() {}
    };

    std::coroutine_handle<promise_type> handle;

    explicit MiniGen(std::coroutine_handle<promise_type> h) : handle(h) {}
    MiniGen(const MiniGen &) = delete;
    MiniGen &operator=(const MiniGen &) = delete;

    ~MiniGen() {
        if (handle) {
            handle.destroy();
        }
    }

    bool next(std::uint64_t *out) {
        if (!handle || handle.done()) {
            return false;
        }
        handle.resume();
        if (handle.done()) {
            return false;
        }
        *out = handle.promise().current;
        return true;
    }
};

MiniGen make_quad(std::uint64_t base) {
    co_yield base + 1ULL;
    co_yield base + 2ULL;
    co_yield base + 3ULL;
    co_yield base + 4ULL;
}

} // namespace

int main(int argc, char **argv) {
    (void)argv;
    std::uint64_t base = (argc >= 1) ? 0ULL : 1ULL;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ volatile("" : "+r"(base) : : "memory");
#endif

    std::uint64_t acc = 0ULL;
    for (std::uint32_t i = 0U; i < 500000U; ++i) {
        MiniGen gen = make_quad(base);
        std::uint64_t v = 0ULL;
        while (gen.next(&v)) {
            acc += v;
        }
    }
    std::printf("%llu\n", static_cast<unsigned long long>(acc));
    return (acc == 5000000ULL) ? 0 : 1;
}
