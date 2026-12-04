// C++20 STL header + explicit template instantiation translation unit (no main())
// modeled after EXPERIMENTS.md Section 5 (`stl_suite.cpp`) for ObjectCompileOnly
// (-c) and FrontendOnly (-fsyntax-only) compilation latency & RSS benchmarking.
#include <algorithm>
#include <coroutine>
#include <cstdint>
#include <map>
#include <numeric>
#include <optional>
#include <string>
#include <variant>
#include <vector>

template class std::vector<int>;
template class std::vector<std::string>;
template class std::map<std::string, std::uint64_t>;

namespace edg_stl_bench {

using ValueVariant = std::variant<std::int64_t, double, std::string>;

std::optional<std::uint64_t> summarize_records(
    const std::vector<int> &keys,
    const std::map<std::string, std::uint64_t> &weights
) {
    if (keys.empty()) {
        return std::nullopt;
    }
    std::vector<int> sorted = keys;
    std::sort(sorted.begin(), sorted.end());
    std::int64_t sum = std::accumulate(sorted.begin(), sorted.end(), std::int64_t{0});
    std::uint64_t acc = static_cast<std::uint64_t>(sum);
    for (const auto &kv : weights) {
        acc ^= kv.second + kv.first.size();
    }
    return acc;
}

std::size_t classify_variants(const std::vector<ValueVariant> &items) {
    std::size_t score = 0U;
    for (const auto &v : items) {
        score += v.index() + 1U;
    }
    return score;
}

} // namespace edg_stl_bench
