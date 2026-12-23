#include <limits.h>

#define ADD __builtin_add_overflow
#define SUB __builtin_sub_overflow
#define MUL __builtin_mul_overflow
#define ADD_P __builtin_add_overflow_p
#define SUB_P __builtin_sub_overflow_p
#define MUL_P __builtin_mul_overflow_p

struct widths {
    unsigned int u : 3;
    signed long s : 40;
};
static struct widths widths;

enum { overflow = ADD_P(INT_MAX, 1, 0), fits = MUL_P(INT_MIN, 1, 0) };
_Static_assert(overflow && !fits, "overflow predicates are integer constants");
_Static_assert(SUB_P(0, 1, 0U), "negative result");
_Static_assert(!ADD_P(-1LL, ULLONG_MAX, 0ULL), "unsigned result after cancellation");
_Static_assert(MUL_P(ULLONG_MAX, ULLONG_MAX, 0ULL), "product beyond signed 128 bits");
_Static_assert(!MUL_P(LLONG_MIN, 1U, 0LL), "signed minimum fits");
_Static_assert(MUL_P(LLONG_MIN, -1, 0LL), "positive magnitude of signed minimum");
_Static_assert(ADD_P(7, 1, widths.u), "unsigned bit-field precision");
_Static_assert(!SUB_P(-(1L << 39), 0, widths.s), "signed bit-field precision");
_Static_assert(SUB_P(-(1L << 39), 1, widths.s), "signed bit-field underflow");
_Static_assert(_Generic(ADD_P(1, 2, 0), _Bool: 1, default: 0), "predicate type");

#define CHECK(line) do { if (!(line)) return __LINE__; } while (0)

int main(void) {
    volatile int imin = INT_MIN, imax = INT_MAX, one = 1, zero = 0, minus_one = -1;
    volatile long long smin = LLONG_MIN, smax = LLONG_MAX;
    volatile unsigned long long umax = ULLONG_MAX, two = 2;
    int i;
    unsigned int u;
    long long s;
    unsigned long long w;
    volatile signed char small;

    CHECK(ADD(imax, one, &i) && i == INT_MIN);
    CHECK(SUB(imin, one, &i) && i == INT_MAX);
    CHECK(MUL(imin, minus_one, &i) && i == INT_MIN);
    CHECK(!MUL(imin, one, &i) && i == INT_MIN);
    CHECK(SUB(zero, one, &u) && u == UINT_MAX);
    CHECK(!ADD(imin, (unsigned)imax + 1U, &u) && u == 0);
    CHECK(ADD(imax, one, &small) && small == 0);
    CHECK(!SUB(minus_one, 127U, &small) && small == SCHAR_MIN);
    CHECK(SUB(minus_one, 128U, &small) && small == SCHAR_MAX);
    CHECK(ADD(umax, one, &w) && w == 0);
    CHECK(!SUB(umax, smax, &w) && w == (1ULL << 63));
    CHECK(SUB(umax, minus_one, &s) && s == 0);
    CHECK(ADD(smin, minus_one, &s) && s == LLONG_MAX);
    CHECK(!MUL(smin, 1U, &s) && s == LLONG_MIN);
    CHECK(MUL(smin, two, &s) && s == 0);
    CHECK(MUL(umax, umax, &w) && w == 1);
    CHECK(MUL(minus_one, umax, &w) && w == 1);
    CHECK(!MUL(zero, umax, &w) && w == 0);
    CHECK(!MUL(umax, zero, &w) && w == 0);

    CHECK(__builtin_sadd_overflow(imax, one, &i) && i == INT_MIN);
    CHECK(__builtin_ssub_overflow(imin, one, &i) && i == INT_MAX);
    CHECK(__builtin_smul_overflow(imin, minus_one, &i) && i == INT_MIN);
    CHECK(__builtin_uadd_overflow(UINT_MAX, one, &u) && u == 0);
    CHECK(__builtin_usub_overflow(zero, one, &u) && u == UINT_MAX);
    CHECK(!__builtin_umul_overflow(two, one, &u) && u == 2);
    long l;
    unsigned long ul;
    CHECK(__builtin_saddl_overflow(LONG_MAX, one, &l) && l == LONG_MIN);
    CHECK(__builtin_ssubl_overflow(LONG_MIN, one, &l) && l == LONG_MAX);
    CHECK(__builtin_smull_overflow(LONG_MIN, minus_one, &l) && l == LONG_MIN);
    CHECK(__builtin_uaddl_overflow(ULONG_MAX, one, &ul) && ul == 0);
    CHECK(__builtin_usubl_overflow(zero, one, &ul) && ul == ULONG_MAX);
    CHECK(__builtin_umull_overflow(ULONG_MAX, two, &ul) && ul == ULONG_MAX - 1);
    CHECK(__builtin_saddll_overflow(smax, one, &s) && s == LLONG_MIN);
    CHECK(__builtin_ssubll_overflow(smin, one, &s) && s == LLONG_MAX);
    CHECK(__builtin_smulll_overflow(smin, minus_one, &s) && s == LLONG_MIN);
    CHECK(__builtin_uaddll_overflow(umax, one, &w) && w == 0);
    CHECK(__builtin_usubll_overflow(zero, one, &w) && w == ULLONG_MAX);
    CHECK(__builtin_umulll_overflow(umax, two, &w) && w == ULLONG_MAX - 1);
    volatile unsigned long long wide = 1ULL << 32;
    CHECK(!__builtin_uadd_overflow(wide, one, &u) && u == 1);

    int a = 1, b = 2, results[2], *p = results;
    CHECK(!ADD(a++, b++, p++) && a == 2 && b == 3 && p == results + 1 && results[0] == 3);
    CHECK(ADD_P(imax, one, (a++, (int)0)) && a == 3);
    CHECK(!SUB_P(imin, zero, (b++, (long)0)) && b == 4);
    CHECK(MUL_P(4U, two, widths.u));
    CHECK(!MUL_P(smin, one, 0LL));
    _Bool ov = ADD(imax, one, &i);
    return !ov;
}
