// Pure C++20 frontend syntax, concepts, consteval, and template Sema workload
// (`TestKind::FrontendSyntaxOnly`) comparing `edg-fe-cpp`, `clang-fe-cpp`, and `gcc-fe-cpp`.
#include <concepts>
#include <cstddef>
#include <cstdint>
#include <type_traits>
#include <utility>

namespace edg_fe_bench {

template <typename T>
concept ArithmeticRing = std::integral<T> || std::floating_point<T>;

template <ArithmeticRing T, std::size_t N>
struct SmallTensor {
    T data[N];

    constexpr T dot(const SmallTensor &rhs) const noexcept {
        T acc = T{};
        for (std::size_t i = 0U; i < N; ++i) {
            acc += data[i] * rhs.data[i];
        }
        return acc;
    }
};

consteval std::uint64_t compile_time_binomial_sum(std::uint32_t n) {
    std::uint64_t acc = 0ULL;
    for (std::uint32_t i = 1U; i <= n; ++i) {
        acc += static_cast<std::uint64_t>(i) * static_cast<std::uint64_t>(i + 1U);
    }
    return acc;
}

static_assert(compile_time_binomial_sum(16U) == 1632ULL);

template <std::size_t... Is>
constexpr std::uint64_t tensor_instantiation_probe(std::index_sequence<Is...>) {
    return (SmallTensor<std::uint64_t, (Is % 8U) + 1U>{{1ULL}}.data[0] + ...);
}

constexpr std::uint64_t kVerifiedProbe =
    tensor_instantiation_probe(std::make_index_sequence<48>{});
static_assert(kVerifiedProbe == 48ULL);

} // namespace edg_fe_bench
