/* Result types of GNU integer builtins on x86-64 LP64 must match gcc
   (e.g. `__builtin_bswap64` returns `unsigned long`, `__builtin_expect`
   returns `long`). */
#include <stdio.h>

#define TY(x) _Generic((x), \
    unsigned short: "ushort", \
    int: "int", \
    unsigned int: "uint", \
    long: "long", \
    unsigned long: "ulong", \
    long long: "llong", \
    unsigned long long: "ullong", \
    default: "other")

struct Pair {
    int a;
    long b;
};

int main(void) {
    volatile unsigned short u16 = 0x1234;
    volatile unsigned int u32 = 0x12345678U;
    volatile unsigned long u64 = 0x0123456789abcdefUL;
    volatile unsigned long long ull = 0x0123456789abcdefULL;
    volatile int vi = 5;
    volatile long vl = -7L;
    volatile long long vll = -9LL;

    printf("bswap16: %s %s\n", TY(__builtin_bswap16(0)), TY(__builtin_bswap16(u16)));
    printf("bswap32: %s %s\n", TY(__builtin_bswap32(0)), TY(__builtin_bswap32(u32)));
    printf("bswap64: %s %s\n", TY(__builtin_bswap64(0)), TY(__builtin_bswap64(u64)));
    printf("bswap64_ull: %s\n", TY(__builtin_bswap64(ull)));
    printf("clz: %s %s %s\n",
           TY(__builtin_clz(1)), TY(__builtin_clzl(1)), TY(__builtin_clzll(1)));
    printf("clz_rt: %s %s %s\n",
           TY(__builtin_clz(u32)), TY(__builtin_clzl(u64)), TY(__builtin_clzll(ull)));
    printf("ctz: %s %s %s\n",
           TY(__builtin_ctz(1)), TY(__builtin_ctzl(1)), TY(__builtin_ctzll(1)));
    printf("ctz_rt: %s %s %s\n",
           TY(__builtin_ctz(u32)), TY(__builtin_ctzl(u64)), TY(__builtin_ctzll(ull)));
    printf("popcount: %s %s %s\n",
           TY(__builtin_popcount(1)), TY(__builtin_popcountl(1)), TY(__builtin_popcountll(1)));
    printf("popcount_rt: %s %s %s\n",
           TY(__builtin_popcount(u32)), TY(__builtin_popcountl(u64)), TY(__builtin_popcountll(ull)));
    printf("parity: %s %s %s\n",
           TY(__builtin_parity(1)), TY(__builtin_parityl(1)), TY(__builtin_parityll(1)));
    printf("parity_rt: %s %s %s\n",
           TY(__builtin_parity(u32)), TY(__builtin_parityl(u64)), TY(__builtin_parityll(ull)));
    printf("ffs: %s %s %s\n",
           TY(__builtin_ffs(1)), TY(__builtin_ffsl(1)), TY(__builtin_ffsll(1)));
    printf("ffs_rt: %s %s %s\n",
           TY(__builtin_ffs(vi)), TY(__builtin_ffsl(vl)), TY(__builtin_ffsll(vll)));
    printf("abs: %s %s %s\n",
           TY(__builtin_abs(vi)), TY(__builtin_labs(vl)), TY(__builtin_llabs(vll)));
    printf("expect: %s %s %s\n",
           TY(__builtin_expect(1, 1)), TY(__builtin_expect(vi, 1)), TY(__builtin_expect(u64, 1)));
    printf("expect_prob: %s %s\n",
           TY(__builtin_expect_with_probability(1, 1, 0.5)),
           TY(__builtin_expect_with_probability(vi, 1, 0.5)));
    printf("constant_p: %s %s\n",
           TY(__builtin_constant_p(1)), TY(__builtin_constant_p(vi)));
    printf("strlen: %s\n", TY(__builtin_strlen("abc")));
    printf("signbit: %s\n", TY(__builtin_signbit(1.0)));
    printf("isgreater: %s\n", TY(__builtin_isgreater(1.0, 2.0)));
    printf("offsetof: %s\n", TY(__builtin_offsetof(struct Pair, b)));
    printf("compat: %s\n", TY(__builtin_types_compatible_p(int, int)));
    return 0;
}
