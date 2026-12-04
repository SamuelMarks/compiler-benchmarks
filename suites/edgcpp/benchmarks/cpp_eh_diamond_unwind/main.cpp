#include <cstdint>
#include <cstdio>

#if defined(_MSC_VER)
#define BENCH_NOINLINE __declspec(noinline)
#else
#define BENCH_NOINLINE __attribute__((noinline))
#endif

namespace {

struct VBase {
    long v = 100L;
};

struct Left : virtual VBase {
    long l = 10L;
};

struct Right : virtual VBase {
    long r = 20L;
};

struct MostDerived : Left, Right {
    long d = 30L;
    explicit MostDerived(long val) {
        v = val;
    }
};

struct UnwindGuard {
    std::uint64_t *cleanups;
    ~UnwindGuard() {
        *cleanups += 1ULL;
    }
};

BENCH_NOINLINE void unwind_chain(int depth, long payload, std::uint64_t *cleanups) {
    if (depth <= 0) {
        throw MostDerived(payload);
    }
    UnwindGuard g{cleanups};
    unwind_chain(depth - 1, payload, cleanups);
}

BENCH_NOINLINE void rethrow_bridge(int depth, long payload, std::uint64_t *cleanups) {
    try {
        unwind_chain(depth, payload, cleanups);
    } catch (Right &rt) {
        if (rt.r != 20L) {
            return;
        }
        throw;
    }
}

} // namespace

int main(int argc, char **argv) {
    (void)argv;
    int depth = (argc >= 1) ? 10 : 0;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ volatile("" : "+r"(depth) : : "memory");
#endif

    std::uint64_t caught_sum = 0ULL;
    std::uint64_t cleanups = 0ULL;
    for (std::uint32_t i = 0U; i < 5000U; ++i) {
        long expected_v = 100L + static_cast<long>(i & 7U);
        try {
            rethrow_bridge(depth, expected_v, &cleanups);
        } catch (VBase &vb) {
            if (vb.v != expected_v) {
                return 2;
            }
            caught_sum += static_cast<std::uint64_t>(vb.v);
        }
    }

    std::uint64_t total = caught_sum + cleanups;
    std::printf("%llu\n", static_cast<unsigned long long>(total));
    return (total == 567500ULL) ? 0 : 1;
}
