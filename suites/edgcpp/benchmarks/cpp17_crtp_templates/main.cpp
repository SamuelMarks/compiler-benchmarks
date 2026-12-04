#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <utility>

namespace {

template <typename Derived, std::size_t K>
struct CrtpBase {
    constexpr std::uint64_t evaluate(std::uint64_t runtime_bias) const noexcept {
        return static_cast<const Derived *>(this)->compute(runtime_bias);
    }
};

template <std::size_t K>
struct CrtpLeaf : CrtpBase<CrtpLeaf<K>, K> {
    constexpr std::uint64_t compute(std::uint64_t runtime_bias) const noexcept {
        return static_cast<std::uint64_t>(K + 1U) + runtime_bias;
    }
};

template <std::size_t... Is>
std::uint64_t evaluate_pack(std::uint64_t runtime_bias, std::index_sequence<Is...>) noexcept {
    return (CrtpLeaf<Is>{}.evaluate(runtime_bias) + ...);
}

} // namespace

int main(int argc, char **argv) {
    (void)argv;
    std::uint64_t bias = (argc >= 1) ? 0ULL : 1ULL;
#if defined(__GNUC__) || defined(__clang__)
    __asm__ volatile("" : "+r"(bias) : : "memory");
#endif

    std::uint64_t total = 0ULL;
    for (std::uint32_t i = 0U; i < 200000U; ++i) {
        total += evaluate_pack(bias, std::make_index_sequence<64>{});
    }
    std::printf("%llu\n", static_cast<unsigned long long>(total));
    return (total == 416000000ULL) ? 0 : 1;
}
