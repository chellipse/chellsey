/* Sparse cases spread over the whole int / long long range, in unsorted
   source order, with the ends of each range present. */
#include <limits.h>

static int classify(int x) {
    switch (x) {
        case 2000000000: return 5;
        case INT_MIN: return 1;
        case -123456789: return 2;
        case 42: return 3;
        case INT_MAX: return 4;
        default: return 9;
    }
}

static int classify_ll(long long x) {
    switch (x) {
        case 5000000000LL: return 3;
        case -5000000000LL: return 1;
        case LLONG_MAX: return 4;
        case LLONG_MIN: return 2;
        default: return 9;
    }
}

int main(void) {
    int fails = 0;
    if (classify(INT_MIN) != 1) fails += 1;
    if (classify(-123456789) != 2) fails += 1;
    if (classify(42) != 3) fails += 1;
    if (classify(INT_MAX) != 4) fails += 1;
    if (classify(2000000000) != 5) fails += 1;
    if (classify(0) != 9) fails += 1;
    if (classify(INT_MIN + 1) != 9) fails += 1;
    if (classify_ll(LLONG_MIN) != 2) fails += 1;
    if (classify_ll(-5000000000LL) != 1) fails += 1;
    if (classify_ll(0LL) != 9) fails += 1;
    if (classify_ll(5000000000LL) != 3) fails += 1;
    if (classify_ll(LLONG_MAX) != 4) fails += 1;
    return fails;
}
