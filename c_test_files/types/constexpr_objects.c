// std: c23
// `constexpr` objects: constant initializers usable in constant
// expressions (array sizes, enum values, case labels, static asserts,
// other constexpr initializers), implicitly const.
#include <stdio.h>

constexpr int cx = 40;
constexpr int cy = cx + 2;
constexpr long cl = 100L;
constexpr const int *cp = nullptr;
constexpr int carr[2] = {3, 4};
enum { E = cy };

static_assert(cx == 40 && cy == 42);

static int block_cx(void) {
    constexpr int bx = 7;
    int a[bx];
    return (int)sizeof(a) + bx;
}

int main(void) {
    int arr[cy];
    int which = 0;
    switch (42) {
    case cy: which = 1; break;
    default: break;
    }
    int flavor = _Generic(cy, long: 1, int: 2, default: 3);
    printf("%d %d %d %zu\n", cx + E, carr[1], which, sizeof(arr) + sizeof(cl));
    return cx == 40 && cy == 42 && cl == 100 && carr[0] == 3 && cp == nullptr
        && which == 1 && flavor == 2 && block_cx() == 7 * 4 + 7 ? 0 : 1;
}
