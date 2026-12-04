#include <stdint.h>
#include <stdio.h>

struct Bucket {
    uint64_t weight;
    uint32_t tag;
    uint32_t step;
};

static const uint32_t kMix[16] = {
    3U, 5U, 7U, 11U, 13U, 17U, 19U, 23U,
    29U, 31U, 37U, 41U, 43U, 47U, 53U, 59U
};

static uint64_t opaque_one(int argc) {
    uint64_t val = (argc >= 1) ? 1ULL : 0ULL;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ volatile("" : "+r"(val) : : "memory");
#else
    volatile uint64_t sink = val;
    val = sink;
#endif
    return val;
}

static void run_alias_sweep(
    struct Bucket *buckets,
    uint32_t *step_cursor,
    uint64_t scale,
    uint32_t cycles
) {
    for (uint32_t c = 0U; c < cycles; ++c) {
        for (uint32_t i = 0U; i < 64U; ++i) {
            struct Bucket *b = &buckets[i];
            *step_cursor = c ^ i;
            b->weight += (uint64_t)kMix[b->tag] * scale;
        }
    }
}

int main(int argc, char **argv) {
    (void)argv;
    struct Bucket buckets[64];
    uint32_t scratch_step = 0U;
    for (uint32_t i = 0U; i < 64U; ++i) {
        buckets[i].weight = (uint64_t)(i + 1U);
        buckets[i].tag = i & 15U;
        buckets[i].step = 1U;
    }

    uint64_t scale = opaque_one(argc);
    run_alias_sweep(buckets, &scratch_step, scale, 400000U);

    uint64_t total = 0ULL;
    for (uint32_t i = 0U; i < 64U; ++i) {
        total += buckets[i].weight;
    }
    if (scratch_step == 0xFFFFFFFFU) {
        total += 1ULL;
    }
    printf("%llu\n", (unsigned long long)total);
    return (total == 700802080ULL) ? 0 : 1;
}
