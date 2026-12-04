#include <cstdint>
#include <cstdio>

#if defined(_MSC_VER)
#define BENCH_NOINLINE __declspec(noinline)
#else
#define BENCH_NOINLINE __attribute__((noinline))
#endif

namespace {

struct NonThrowingEx {
    std::uint64_t code;
};

inline void memory_fence(std::uint64_t *ptr) {
#if defined(__GNUC__) || defined(__clang__)
    __asm__ volatile("" : "+r"(ptr) : : "memory");
#else
    volatile std::uint64_t tmp = *ptr;
    *ptr = tmp;
#endif
}

struct ScopeGuard {
    std::uint64_t *acc;
    std::uint64_t delta;
    ~ScopeGuard() {
        *acc += delta;
        memory_fence(acc);
    }
};

BENCH_NOINLINE void level1(std::uint64_t *acc, int gate) {
    ScopeGuard g{acc, 5ULL};
    if (gate < 0) {
        throw NonThrowingEx{99ULL};
    }
    *acc += 1ULL;
}

BENCH_NOINLINE void level2(std::uint64_t *acc, int gate) {
    ScopeGuard g{acc, 4ULL};
    try {
        level1(acc, gate);
    } catch (const NonThrowingEx &ex) {
        *acc += ex.code;
    }
}

BENCH_NOINLINE void level3(std::uint64_t *acc, int gate) {
    ScopeGuard g{acc, 3ULL};
    try {
        level2(acc, gate);
    } catch (const NonThrowingEx &ex) {
        *acc += ex.code;
    }
}

BENCH_NOINLINE void level4(std::uint64_t *acc, int gate) {
    ScopeGuard g{acc, 2ULL};
    try {
        level3(acc, gate);
    } catch (const NonThrowingEx &ex) {
        *acc += ex.code;
    }
}

} // namespace

int main(int argc, char **argv) {
    (void)argv;
    int gate = (argc >= 1) ? 1 : -1;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ volatile("" : "+r"(gate) : : "memory");
#endif

    std::uint64_t acc = 0ULL;
    for (std::uint32_t i = 0U; i < 2000000U; ++i) {
        level4(&acc, gate);
    }
    std::printf("%llu\n", static_cast<unsigned long long>(acc));
    return (acc == 30000000ULL) ? 0 : 1;
}
