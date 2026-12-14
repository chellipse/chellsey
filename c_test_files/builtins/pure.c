// gcc's pure builtins: `__builtin_expect`, `__builtin_constant_p` and
// `__builtin_types_compatible_p` fold at compile time without evaluating
// their operands; the bit builtins fold on constants and call libgcc
// helpers on values; the floating constants are the usual infinities/NaN.
static int calls;
static int f(void) {
    calls++;
    return 7;
}

struct S {
    int a;
};

_Static_assert(__builtin_constant_p(1 + 2), "arithmetic constant");
_Static_assert(__builtin_popcount(0xff) == 8, "popcount folds");
_Static_assert(__builtin_bswap32(0x12345678U) == 0x78563412U, "bswap32 folds");
static int static_pop = __builtin_popcount(3);

int main(void) {
    if (__builtin_expect(1, 1) != 1) return 1;
    if (__builtin_expect(f(), 1) != 7 || calls != 1) return 2;
    if (__builtin_constant_p(1 + 2) != 1) return 3;
    volatile int x = 3;
    if (__builtin_constant_p(x) != 0) return 4;
    if (__builtin_constant_p(f()) != 0 || calls != 1) return 5;
    if (__builtin_constant_p(sizeof(int)) != 1) return 6;
    if (__builtin_types_compatible_p(int, long) != 0) return 7;
    if (__builtin_types_compatible_p(int, int) != 1) return 8;
    if (__builtin_types_compatible_p(const int, int) != 1) return 9;
    if (__builtin_types_compatible_p(const int *, int *) != 0) return 10;
    if (__builtin_types_compatible_p(struct S, struct S) != 1) return 11;
    if (__builtin_types_compatible_p(int *, int *) != 1) return 12;
    if (__builtin_popcount(0xff) != 8) return 13;
    if (__builtin_popcountl(0xffL) != 8) return 14;
    if (__builtin_popcountll(-1LL) != 64) return 15;
    if (__builtin_popcount(f()) != 3 || calls != 2) return 16;
    if (__builtin_clz(1) != 31) return 17;
    if (__builtin_clz(0x80000000U) != 0) return 18;
    if (__builtin_clzl(1L) != 63) return 19;
    if (__builtin_clzll(f()) != 61 || calls != 3) return 20;
    if (__builtin_ctz(1) != 0) return 21;
    if (__builtin_ctz(0x100) != 8) return 22;
    if (__builtin_ctzll(0x100) != 8) return 23;
    if (__builtin_bswap16(0x1234) != 0x3412) return 24;
    if (__builtin_bswap32(0x12345678U) != 0x78563412U) return 25;
    if (__builtin_bswap64(0x0123456789abcdefULL) != 0xefcdab8967452301ULL) return 26;
    if (__builtin_bswap32(f()) != 0x07000000U) return 27;
    if (__builtin_parity(0xff) != 0 || __builtin_parity(0x1ff) != 1) return 28;
    if (__builtin_inf() <= 0) return 29;
    if (__builtin_huge_val() != __builtin_inf()) return 30;
    if (__builtin_inff() <= 0) return 31;
    if (__builtin_infl() <= 0) return 32;
    double nan = __builtin_nan("");
    if (nan == nan) return 33;
    float nanf = __builtin_nanf("");
    if (nanf == nanf) return 34;
    if (static_pop != 2) return 35;
    if (0) __builtin_unreachable();
    if (0) __builtin_trap();
    return 0;
}
