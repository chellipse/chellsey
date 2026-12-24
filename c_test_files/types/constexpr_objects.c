// std: c23
// `constexpr` objects: constant initializers usable in constant
// expressions (array sizes, enum values, case labels, static asserts,
// other constexpr initializers), implicitly const.
#include <stdio.h>

constexpr int cx = 40;
constexpr int cy = cx + 2;
static constexpr int scx = 11;
constexpr static int csx = 12;
static constexpr auto sca = 13;
constexpr static auto csa = 14;
constexpr long cl = 100L;
constexpr const int *cp = nullptr;
constexpr int carr[2] = {3, 4};
enum { E = cy, ES = scx + csx };

static_assert(cx == 40 && cy == 42 && scx == 11 && csx == 12 && sca == 13 && csa == 14);

static int block_cx(void) {
    constexpr int bx = 7;
    static constexpr int bs1 = 8;
    constexpr static int bs2 = 9;
    register constexpr int br1 = 10;
    constexpr register int br2 = 11;
    static constexpr auto bsa = 12;
    constexpr register auto bra = 13;
    static_assert(bs1 == 8 && bs2 == 9 && br1 == 10 && br2 == 11 && bsa == 12 && bra == 13);
    int a[bx];
    const int *p1 = &bs1;
    const int *p2 = &bs2;
    return (int)sizeof(a) + bx + *p1 + *p2 + br1 + br2 + bsa + bra;
}

int main(void) {
    int arr[cy];
    int which = 0;
    switch (42) {
    case cy: which = 1; break;
    default: break;
    }
    int flavor = _Generic(cy, long: 1, int: 2, default: 3);
    printf("%d %d %d %d %zu\n", cx + E, ES, carr[1], which, sizeof(arr) + sizeof(cl));
    return cx == 40 && cy == 42 && cl == 100 && carr[0] == 3 && cp == nullptr
        && which == 1 && flavor == 2
        && block_cx() == 7 * 4 + 7 + 8 + 9 + 10 + 11 + 12 + 13 ? 0 : 1;
}
