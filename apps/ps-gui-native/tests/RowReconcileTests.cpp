#include "../insights/LauncherLayout.h"
#include "../insights/RowReconcile.h"

#include <algorithm>
#include <cstdint>
#include <iostream>
#include <limits>
#include <random>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace
{
    constexpr std::uint32_t Seed = 0x524F5753;
    std::size_t cases = 0;

    std::size_t Verify(std::vector<int> actual, std::vector<int> const& expected)
    {
        const auto oldSize = actual.size();
        std::size_t mutations = 0;
        omni::insights::ReconcileRows(oldSize, expected.size(),
            [&](std::size_t oldIndex, std::size_t newIndex) {
                return actual.at(oldIndex) == expected.at(newIndex);
            },
            [&](std::size_t index) {
                actual.at(index) = expected.at(index);
                ++mutations;
            },
            [&](std::size_t index) {
                if (index >= actual.size()) { throw std::out_of_range("erase"); }
                actual.erase(actual.begin() + static_cast<std::ptrdiff_t>(index));
                ++mutations;
            },
            [&](std::size_t index) {
                if (index > actual.size()) { throw std::out_of_range("insert"); }
                actual.insert(actual.begin() + static_cast<std::ptrdiff_t>(index), expected.at(index));
                ++mutations;
            });
        ++cases;
        if (actual != expected || mutations > oldSize + expected.size()) {
            throw std::runtime_error("result or mutation bound mismatch at case " + std::to_string(cases));
        }
        return mutations;
    }

    void ExpectMutations(std::vector<int> before, std::vector<int> const& after, std::size_t count)
    {
        if (Verify(std::move(before), after) != count) {
            throw std::runtime_error("unnecessary row churn at case " + std::to_string(cases));
        }
    }

    std::size_t capacityCases = 0;

    void ExpectCapacity(std::size_t realRows, std::size_t pageRows, std::size_t expected)
    {
        ++capacityCases;
        if (omni::insights::RowListCapacity(realRows, pageRows) != expected) {
            throw std::runtime_error("row list capacity mismatch at case "
                + std::to_string(capacityCases));
        }
    }
}

int main()
{
    try {
        ExpectMutations({}, {}, 0);
        ExpectMutations({}, {1}, 1);
        ExpectMutations({1}, {}, 1);
        ExpectMutations({1}, {1}, 0);
        ExpectMutations({1}, {2}, 1);
        ExpectMutations({1, 2, 3, 4}, {1, 5, 3, 4}, 1);
        ExpectMutations({1, 2, 3, 4}, {1, 5, 6, 3, 4}, 2);
        ExpectMutations({1, 2, 3, 4}, {1, 4}, 2);
        ExpectMutations({1, 2, 3}, {3, 2, 1}, 2);
        ExpectMutations(std::vector<int>(50, 1), std::vector<int>(50, 2), 50);
        for (const std::size_t size : {999u, 1000u, 1001u}) {
            ExpectMutations(std::vector<int>(size, 1), std::vector<int>(size, 1), 0);
            ExpectMutations(std::vector<int>(size, 1), std::vector<int>(size, 2), size);
            ExpectMutations({}, std::vector<int>(size, 1), size);
            ExpectMutations(std::vector<int>(size, 1), {}, size);
        }
        // Exhaust every binary sequence through length six, including duplicate identities,
        // both directions of size change, internal unchanged rows and overlapping edges.
        std::vector<std::vector<int>> sequences;
        for (unsigned length = 0; length <= 6; ++length) {
            for (unsigned mask = 0; mask < (1u << length); ++mask) {
                std::vector<int> row;
                for (unsigned bit = 0; bit < length; ++bit) {
                    row.push_back(static_cast<int>((mask >> bit) & 1u));
                }
                sequences.push_back(std::move(row));
            }
        }
        for (auto const& before : sequences) {
            for (auto const& after : sequences) { Verify(before, after); }
        }
        std::mt19937 rng(Seed);
        for (unsigned iteration = 0; iteration < 2000; ++iteration) {
            std::vector<int> before(rng() % 129u);
            std::vector<int> after(rng() % 129u);
            for (auto& item : before) { item = static_cast<int>(rng() % 32u); }
            for (auto& item : after) { item = static_cast<int>(rng() % 32u); }
            Verify(before, after);
        }
        // The stable-capacity rule, at every boundary: no answer pads, a short answer pads to the
        // page, a long answer is never clipped by it, and the page ceiling is not exceeded by the
        // arithmetic itself.
        const std::size_t kWindow = static_cast<std::size_t>(
            omni::insights::launcher::kMaxRowWindow);
        ExpectCapacity(0, 0, 0);
        ExpectCapacity(0, 1, 0);
        ExpectCapacity(0, 7, 0);
        ExpectCapacity(0, kWindow, 0);
        ExpectCapacity(1, 0, 1);
        ExpectCapacity(1, 1, 1);
        ExpectCapacity(1, 2, 2);
        ExpectCapacity(6, 7, 7);
        ExpectCapacity(7, 7, 7);
        ExpectCapacity(8, 7, 8);
        ExpectCapacity(7, 8, 8);
        ExpectCapacity(1, kWindow, kWindow);
        ExpectCapacity(kWindow, kWindow, kWindow);
        ExpectCapacity(kWindow + 1, kWindow, kWindow + 1);
        ExpectCapacity(std::numeric_limits<std::size_t>::max(), 7,
            std::numeric_limits<std::size_t>::max());
        ExpectCapacity(std::numeric_limits<std::size_t>::max(),
            std::numeric_limits<std::size_t>::max(), std::numeric_limits<std::size_t>::max());
        for (std::size_t realRows = 0; realRows <= 40; ++realRows) {
            for (std::size_t pageRows = 0; pageRows <= 40; ++pageRows) {
                const std::size_t capacity = omni::insights::RowListCapacity(realRows, pageRows);
                ++capacityCases;
                if (capacity < realRows) {
                    throw std::runtime_error("capacity clipped the answer");
                }
                if (capacity != (realRows == 0 ? 0 : std::max(realRows, pageRows))) {
                    throw std::runtime_error("capacity is neither the answer nor the page");
                }
            }
        }
        std::cout << "ROW_RECONCILE passed=" << cases << " capacity=" << capacityCases
            << " seed=" << Seed << '\n';
        return 0;
    }
    catch (std::exception const& error) {
        std::cerr << "ROW_RECONCILE failed seed=" << Seed << " " << error.what() << '\n';
        return 1;
    }
}
