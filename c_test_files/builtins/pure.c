// gcc's pure builtins: `__builtin_expect`, `__builtin_constant_p` and
// `__builtin_types_compatible_p` fold at compile time without evaluating
// their operands; the bit builtins fold on constants and call libgcc
// helpers on values; the floating constants are the usual infinities/NaN.
static int calls;
static int f(void) {
    calls++;
    return 7;
}

// A value whose high bits must not leak into the narrower builtins below:
// as `unsigned int` it is 0x00001234, as `unsigned short` 0x1234.
static unsigned long long wide(void) {
    return 0xdeadbeef00001234ULL;
}
static long long negative(void) {
    return -1LL;
}

struct S {
    int a;
};

_Static_assert(__builtin_constant_p(1 + 2), "arithmetic constant");
_Static_assert(__builtin_popcount(0xff) == 8, "popcount folds");
_Static_assert(__builtin_bswap32(0x12345678U) == 0x78563412U, "bswap32 folds");
_Static_assert(__builtin_ffs(0) == 0 && __builtin_ffs(0x100) == 9, "ffs folds");
_Static_assert(__builtin_ffsl(1L << 40) == 41 && __builtin_ffsll(0LL) == 0, "ffsl/ll fold");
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
    if (__builtin_bswap16(wide()) != 0x3412) return 36;
    if (__builtin_bswap32(wide()) != 0x34120000U) return 37;
    if (__builtin_bswap16(f()) != 0x0700 || calls != 5) return 38;
    if (__builtin_clz(wide()) != 19) return 39;
    if (__builtin_ctz(wide()) != 2) return 40;
    if (__builtin_popcount(wide()) != 5) return 41;
    if (__builtin_parity(wide()) != 1) return 42;
    if (__builtin_popcount(negative()) != 32) return 43;
    if (__builtin_clz(negative()) != 0) return 44;
    volatile int z0 = 0;
    volatile long zl = 1L << 40;
    volatile long long zll = 1LL << 62;
    if (__builtin_ffs(z0) != 0) return 45;
    if (__builtin_ffs(f()) != 1 || calls != 6) return 46;
    if (__builtin_ffs(wide()) != 3) return 47;
    if (__builtin_ffs(negative()) != 1) return 48;
    if (__builtin_ffsl(zl) != 41) return 49;
    if (__builtin_ffsll(zll) != 63) return 50;
    if (__builtin_ffsll(0LL) != 0) return 51;
    volatile unsigned long ul = 0x0123456789abcdefUL;
    if (__builtin_bswap64(ul) != 0xefcdab8967452301UL) return 52;
    if (__builtin_clzl(ul) != 7) return 53;
    if (__builtin_ctzl(ul) != 0) return 54;
    if (__builtin_popcountl(ul) != 32) return 55;
    if (__builtin_parityl(ul) != 0) return 56;
    if (__builtin_parityll(zll) != 1) return 57;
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
