#include "../insights/LauncherLayout.h"
#include "../insights/MenuAnchor.h"
#include "../insights/RowReconcile.h"

#include <algorithm>
#include <cmath>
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
    std::size_t positionCases = 0;

    void ExpectPositions(std::size_t realRows, std::size_t pageRows, bool blankQuery,
        std::size_t expected)
    {
        ++positionCases;
        if (omni::insights::RowListPositionCount(realRows, pageRows, blankQuery) != expected) {
            throw std::runtime_error("row list position count mismatch at case "
                + std::to_string(positionCases));
        }
    }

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
        // The empty-answer rule.  A blank query owns no page because there is no card at all; a
        // confirmed zero under a real question keeps the page it would have occupied, so a tab
        // that answers nothing does not release every container the panel realized; every non-zero
        // answer pads and grows exactly as the capacity rule does.
        ExpectPositions(0, 0, true, 0);
        ExpectPositions(0, 7, true, 0);
        ExpectPositions(0, kWindow, true, 0);
        ExpectPositions(0, 0, false, 0);
        ExpectPositions(0, 1, false, 1);
        ExpectPositions(0, 7, false, 7);
        ExpectPositions(0, kWindow, false, kWindow);
        ExpectPositions(0, kWindow + 1, false, kWindow + 1);
        ExpectPositions(1, 7, true, 7);
        ExpectPositions(7, 7, true, 7);
        ExpectPositions(8, 7, false, 8);
        ExpectPositions(std::numeric_limits<std::size_t>::max(), 7, false,
            std::numeric_limits<std::size_t>::max());
        for (std::size_t realRows = 0; realRows <= 40; ++realRows) {
            for (std::size_t pageRows = 0; pageRows <= 40; ++pageRows) {
                for (const bool blankQuery : { false, true }) {
                    ++positionCases;
                    const std::size_t positions =
                        omni::insights::RowListPositionCount(realRows, pageRows, blankQuery);
                    if (positions < realRows) {
                        throw std::runtime_error("position count clipped the answer");
                    }
                    const std::size_t wanted = realRows == 0 && blankQuery ? 0
                        : (realRows > pageRows ? realRows : pageRows);
                    if (positions != wanted) {
                        throw std::runtime_error(
                            "position count is neither the answer nor the page");
                    }
                }
            }
        }
        // KI-2026-11-01-14: the context menu acts on a captured anchor instead of re-reading the
        // active row, so the helpers that judge and place an anchor are covered at every boundary
        // before the launcher is allowed to open a popup with one.
        {
            using omni::insights::IsCopyRowSlot;
            using omni::insights::MenuAnchor;
            using omni::insights::ScaleDipToPixels;
            using omni::insights::ShouldPinForContextMenu;
            using omni::insights::ValidateMenuAnchor;
            const auto expect = [&](bool condition, char const* what) {
                ++cases;
                if (!condition) {
                    throw std::runtime_error(what);
                }
            };

            MenuAnchor anchor;
            anchor.valid = true;
            anchor.path = L"C:\\data\\photo.jpg";
            anchor.objectId = 7;
            anchor.anchorXPx = 100;
            anchor.anchorYPx = 200;
            expect(ValidateMenuAnchor(anchor), "valid anchor rejected");

            const auto reject = [&](MenuAnchor const& candidate, char const* what) {
                expect(!ValidateMenuAnchor(candidate), what);
            };
            MenuAnchor broken = anchor;
            broken.valid = false;
            reject(broken, "invalid flag accepted");
            broken = anchor;
            broken.path.clear();
            reject(broken, "empty path accepted");
            broken = anchor;
            broken.objectId = 0;
            reject(broken, "zero object id accepted");
            broken = anchor;
            broken.anchorXPx = static_cast<long long>(std::numeric_limits<int>::max()) + 1;
            reject(broken, "x above int range accepted");
            broken = anchor;
            broken.anchorYPx = static_cast<long long>(std::numeric_limits<int>::min()) - 1;
            reject(broken, "y below int range accepted");
            broken = anchor;
            broken.anchorXPx = std::numeric_limits<int>::max();
            broken.anchorYPx = std::numeric_limits<int>::min();
            expect(ValidateMenuAnchor(broken), "inclusive int limits rejected");

            long long px = -1;
            expect(ScaleDipToPixels(10.0, 96, px) && px == 10, "96 dpi 10 dip");
            expect(ScaleDipToPixels(10.0, 120, px) && px == 13, "120 dpi 10 dip rounds up");
            expect(ScaleDipToPixels(10.0, 144, px) && px == 15, "144 dpi 10 dip");
            expect(ScaleDipToPixels(10.0, 192, px) && px == 20, "192 dpi 10 dip");
            expect(ScaleDipToPixels(0.0, 96, px) && px == 0, "zero dip");
            expect(ScaleDipToPixels(-10.0, 96, px) && px == -10, "negative dip");
            expect(ScaleDipToPixels(-10.0, 120, px) && px == -13, "negative dip rounds away");
            expect(!ScaleDipToPixels(10.0, 0, px), "zero dpi accepted");
            expect(!ScaleDipToPixels(std::numeric_limits<double>::quiet_NaN(), 96, px),
                "nan dip accepted");
            expect(!ScaleDipToPixels(std::numeric_limits<double>::infinity(), 96, px),
                "infinite dip accepted");
            expect(!ScaleDipToPixels(-std::numeric_limits<double>::infinity(), 96, px),
                "negative infinite dip accepted");
            expect(!ScaleDipToPixels(1.0e9 + 1.0, 96, px), "dip above limit accepted");
            expect(!ScaleDipToPixels(-1.0e9 - 1.0, 96, px), "dip below limit accepted");
            // 1e9 DIP at 192 dpi scales to 2e9 px, which still fits an int; 240 dpi crosses it.
            expect(ScaleDipToPixels(1.0e9, 192, px) && px == 2000000000LL, "large dip inside int range");
            expect(!ScaleDipToPixels(1.0e9, 240, px), "scaled above int range accepted");

            expect(IsCopyRowSlot(-1, 0), "first copy row rejected");
            expect(IsCopyRowSlot(-1, 4), "later copy row rejected");
            expect(!IsCopyRowSlot(0, -1), "listed parent taken as copy");
            expect(!IsCopyRowSlot(-1, -1), "overflow row taken as copy");
            expect(!IsCopyRowSlot(0, 0), "listed row taken as copy");

            broken = anchor;
            broken.copyRow = true;
            expect(ShouldPinForContextMenu(broken), "copy row not pinned");
            broken.copyRow = false;
            expect(!ShouldPinForContextMenu(broken), "parent row pinned");
            broken.valid = false;
            broken.copyRow = true;
            expect(!ShouldPinForContextMenu(broken), "invalid anchor pinned");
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
