// std: gnu23
// __int128 / unsigned __int128 / mode(TI): arithmetic, bitwise, shifts,
// comparisons, switches, enums, static init, constexpr, and conversions.
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>

typedef int ti_s __attribute__((mode(TI)));
typedef unsigned int ti_u __attribute__((mode(TI)));

_Static_assert(__SIZEOF_INT128__ == 16, "macro");
_Static_assert(sizeof(__int128) == 16 && _Alignof(__int128) == 16, "i128 layout");
_Static_assert(sizeof(unsigned __int128) == 16 && _Alignof(unsigned __int128) == 16, "u128 layout");
_Static_assert(sizeof(__int128__) == 16 && sizeof(__int128_t) == 16 && sizeof(__uint128_t) == 16, "aliases");
_Static_assert(sizeof(ti_s) == 16 && sizeof(ti_u) == 16, "mode(TI)");
_Static_assert(_Generic((__int128)0, __int128: 1, long long: 2, default: 3) == 1, "generic s");
_Static_assert(_Generic((unsigned __int128)0, unsigned __int128: 1, unsigned long long: 2, default: 3) == 1, "generic u");
_Static_assert(_Generic((ti_s)0, __int128: 1, default: 0) == 1, "ti_s == __int128");
_Static_assert(_Generic((ti_u)0, unsigned __int128: 1, default: 0) == 1, "ti_u == unsigned __int128");

constexpr unsigned __int128 CX_U = ((unsigned __int128)0x0123456789abcdefULL << 64) | 0xfedcba9876543210ULL;
constexpr __int128 CX_S = -((__int128)1 << 100) - 12345;
_Static_assert((CX_U >> 64) == 0x0123456789abcdefULL, "cx_u hi");
_Static_assert((uint64_t)CX_U == 0xfedcba9876543210ULL, "cx_u lo");
_Static_assert(CX_S < 0 && (CX_S + ((__int128)1 << 100)) == -12345, "cx_s");

enum WideEnum : __int128 {
    WE_NEG = -((__int128)1 << 90),
    WE_POS = (__int128)1 << 90,
};
_Static_assert(sizeof(enum WideEnum) == 16, "enum size");

static unsigned __int128 g_u = CX_U;
static __int128 g_s = CX_S;
static __int128 g_arr[2] = { (__int128)1 << 80, -((__int128)1 << 80) };

static void p128(const char *tag, unsigned __int128 v) {
    printf("%s=%016llx%016llx\n", tag, (unsigned long long)(v >> 64), (unsigned long long)v);
}

static unsigned __int128 mk(uint64_t hi, uint64_t lo) {
    return ((unsigned __int128)hi << 64) | (unsigned __int128)lo;
}

static int sw_signed(volatile __int128 x) {
    __int128 v = x;
    switch (v) {
    case -((__int128)1 << 70): return 1;
    case (__int128)1 << 70: return 2;
    case ((__int128)5 << 64) ... ((__int128)5 << 64) + 10: return 3;
    case 0: return 4;
    default: return 5;
    }
}

static int sw_unsigned(volatile unsigned __int128 x) {
    unsigned __int128 v = x;
    switch (v) {
    case (unsigned __int128)1 << 127: return 10;
    case ((unsigned __int128)1 << 127) | 1: return 11;
    case ((unsigned __int128)3 << 90) ... ((unsigned __int128)3 << 90) + 5: return 12;
    default: return 13;
    }
}

int main(void) {
    p128("gu", g_u);
    p128("gs", (unsigned __int128)g_s);
    p128("arr0", (unsigned __int128)g_arr[0]);
    p128("arr1", (unsigned __int128)g_arr[1]);
    p128("we_neg", (unsigned __int128)WE_NEG);
    p128("we_pos", (unsigned __int128)WE_POS);

    volatile unsigned __int128 va = mk(0x1122334455667788ULL, 0xffffffffffffffffULL);
    volatile unsigned __int128 vb = mk(0x0000000000000005ULL, 0x0000000000000007ULL);
    unsigned __int128 a = va, b = vb;
    p128("add", a + b);
    p128("sub", a - b);
    p128("sub_wrap", b - a);
    p128("mul", a * b);
    p128("udiv", a / b);
    p128("urem", a % b);
    p128("and", a & b);
    p128("or", a | b);
    p128("xor", a ^ b);
    p128("not", ~a);

    volatile __int128 vsa = -((__int128)mk(0x0000000000010000ULL, 0x123456789abcdef0ULL));
    volatile __int128 vsb = (__int128)mk(0x0000000000000003ULL, 0x0000000000000005ULL);
    __int128 sa = vsa, sb = vsb;
    p128("sdiv1", (unsigned __int128)(sa / sb));
    p128("srem1", (unsigned __int128)(sa % sb));
    p128("sdiv2", (unsigned __int128)(sa / -sb));
    p128("srem2", (unsigned __int128)(sa % -sb));
    p128("neg", (unsigned __int128)(-sa));

    int shifts[] = { 0, 1, 31, 63, 64, 65, 96, 127 };
    for (int i = 0; i < 8; i++) {
        volatile int k = shifts[i];
        printf("sh%d:", k);
        p128("l", a << k);
        p128("ur", a >> k);
        p128("sr", (unsigned __int128)(sa >> k));
    }
    p128("shc64", a << 64);
    p128("shc65", a >> 65);
    p128("shcs96", (unsigned __int128)(sa >> 96));

    __int128 sc[] = { -((__int128)1 << 100), -1, 0, 1, (__int128)1 << 100 };
    for (int i = 0; i < 5; i++) {
        for (int j = 0; j < 5; j++) {
            volatile __int128 x = sc[i], y = sc[j];
            printf("%d%d%d%d%d%d", x == y, x != y, x < y, x <= y, x > y, x >= y);
        }
        printf("\n");
    }
    unsigned __int128 uc[] = { 0, 1, (unsigned __int128)1 << 64, (unsigned __int128)1 << 127, ~(unsigned __int128)0 };
    for (int i = 0; i < 5; i++) {
        for (int j = 0; j < 5; j++) {
            volatile unsigned __int128 x = uc[i], y = uc[j];
            printf("%d%d%d%d%d%d", x == y, x != y, x < y, x <= y, x > y, x >= y);
        }
        printf("\n");
    }

    printf("sw=%d,%d,%d,%d,%d|%d,%d,%d,%d\n",
        sw_signed(-((__int128)1 << 70)),
        sw_signed((__int128)1 << 70),
        sw_signed(((__int128)5 << 64) + 7),
        sw_signed(0),
        sw_signed(99),
        sw_unsigned((unsigned __int128)1 << 127),
        sw_unsigned(((unsigned __int128)1 << 127) | 1),
        sw_unsigned(((unsigned __int128)3 << 90) + 3),
        sw_unsigned(42));

    // Compound assignment & inc/dec
    unsigned __int128 ca = mk(0, 0xffffffffffffffffULL);
    ca++;
    p128("inc", ca);
    ca--;
    p128("dec", ca);
    ca += mk(1, 2);
    ca ^= mk(0xaa, 0xbb);
    ca <<= 5;
    p128("ca", ca);

    // Float / _Float128 / _Float16 / bool / narrow conversions
    volatile __int128 fc_s = -((__int128)1 << 80) - 7;
    volatile unsigned __int128 fc_u = ((unsigned __int128)1 << 90) + 12345;
    printf("f=%.3e %.3e %.3Le %.3e %.3e %.3Le\n",
        (double)(float)fc_s, (double)fc_s, (long double)fc_s,
        (double)(float)fc_u, (double)fc_u, (long double)fc_u);
    volatile float vf = -1.5e20f;
    volatile double vd = 3.25e25;
    volatile long double vld = -7.5e28L;
    volatile _Float128 vq = 123456789012345678901234567890.0q;
    p128("fix_sf", (unsigned __int128)(__int128)vf);
    p128("fix_df", (unsigned __int128)(__int128)vd);
    p128("fix_udf", (unsigned __int128)vd);
    p128("fix_xf", (unsigned __int128)(__int128)vld);
    p128("fix_tf", (unsigned __int128)(__int128)vq);
    p128("fix_utf", (unsigned __int128)vq);
    volatile _Float128 qfroms = (_Float128)fc_s;
    volatile _Float128 qfromu = (_Float128)fc_u;
    printf("tf=%.6e %.6e\n", (double)qfroms, (double)qfromu);
    volatile _Float16 fh = (_Float16)((__int128)1234);
    printf("hf=%d\n", (int)(__int128)fh);

    volatile __int128 hi_only = (__int128)1 << 80;
    printf("bool=%d,%d,%d\n", (bool)hi_only, !hi_only, hi_only ? 1 : 0);

    // Pointer arithmetic with __int128 index
    int nums[4] = { 10, 20, 30, 40 };
    volatile __int128 idx = 2;
    int *p = nums + idx;
    p += (__int128)1;
    printf("ptr=%d,%d\n", nums[idx], *p);
    return 0;
}
