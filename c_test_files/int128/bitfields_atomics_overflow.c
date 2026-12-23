// std: gnu23
// 128-bit bit-fields (natural, packed 17-byte, static init), 128-bit atomics
// via libatomic, and __builtin_*_overflow / <stdckdint.h> on __int128.
#include <stdatomic.h>
#include <stdbool.h>
#include <stdckdint.h>
#include <stdint.h>
#include <stdio.h>

static void p128(const char *tag, unsigned __int128 v) {
    printf("%s=%016llx%016llx\n", tag, (unsigned long long)(v >> 64), (unsigned long long)v);
}

struct Natural {
    __int128 a : 100;
    unsigned __int128 b : 28;
    __int128 c : 5;
    unsigned __int128 d : 123;
};
struct __attribute__((packed)) Packed17 {
    unsigned char tag : 3;
    unsigned __int128 full : 128;
    unsigned char tail : 5;
};
struct __attribute__((packed)) PackedSigned {
    unsigned char tag : 5;
    __int128 s : 100;
    unsigned char tail : 3;
};
struct BfTyping {
    __int128 b64 : 64;
    __int128 b65 : 65;
};

_Static_assert(sizeof(struct Natural) == 32 && _Alignof(struct Natural) == 16, "nat");
_Static_assert(sizeof(struct Packed17) == 17 && _Alignof(struct Packed17) == 1, "p17");
_Static_assert(sizeof(struct PackedSigned) == 14 && _Alignof(struct PackedSigned) == 1, "ps");
_Static_assert(!__atomic_always_lock_free(16, 0), "16B not always lock-free");

_Static_assert(__builtin_add_overflow_p((__int128)1 << 126, (__int128)1 << 126, (__int128)0) == 1, "");
_Static_assert(__builtin_add_overflow_p((__int128)1 << 126, ((__int128)1 << 126) - 1, (__int128)0) == 0, "");
_Static_assert(__builtin_sub_overflow_p((unsigned __int128)0, (unsigned __int128)1, (__int128)0) == 0, "");
_Static_assert(__builtin_sub_overflow_p((unsigned __int128)0, (unsigned __int128)1, (unsigned __int128)0) == 1, "");
_Static_assert(__builtin_mul_overflow_p((unsigned __int128)1 << 64, (unsigned __int128)1 << 64, (unsigned __int128)0) == 1, "");
_Static_assert(__builtin_mul_overflow_p((unsigned __int128)1 << 64, ((unsigned __int128)1 << 64) - 1, (unsigned __int128)0) == 0, "");

static struct Natural g_nat = {
    -((__int128)1 << 99),
    0xabcdef1U,
    -13,
    ((unsigned __int128)0x123456789abcdef0ULL << 59) | 0x7ffffffffffffffULL
};
static struct Packed17 g_p17 = {
    5,
    (((unsigned __int128)0xfedcba9876543210ULL) << 64) | 0x0123456789abcdefULL,
    29
};
static struct PackedSigned g_ps = { 19, -((__int128)1 << 98) - 7, 6 };

static _Atomic unsigned __int128 g_au = 0;
static _Atomic __int128 g_as = 0;

int main(void) {
    struct BfTyping bt = { -1, -1 };
    printf("bft=%zu,%zu,%d,%d\n",
        sizeof(bt.b64 + 0), sizeof(bt.b65 + 0),
        _Generic(bt.b64, long: 1, __int128: 2, default: 3),
        _Generic(bt.b65, long: 1, __int128: 2, default: 3));

    p128("gn.a", (unsigned __int128)g_nat.a);
    p128("gn.b", g_nat.b);
    p128("gn.c", (unsigned __int128)g_nat.c);
    p128("gn.d", g_nat.d);
    printf("p17=%u/%u ", g_p17.tag, g_p17.tail);
    p128("full", g_p17.full);
    printf("ps=%u/%u ", g_ps.tag, g_ps.tail);
    p128("s", (unsigned __int128)g_ps.s);

    struct Packed17 lp = { 3, 0, 17 };
    lp.full = (((unsigned __int128)0x1122334455667788ULL) << 64) | 0x99aabbccddeeff01ULL;
    lp.full += 5;
    printf("lp=%u/%u ", lp.tag, lp.tail);
    p128("lp.full", lp.full);

    struct Natural ln = { 0 };
    ln.a = -1;
    ln.b = 0x1234567;
    ln.c = -16;
    ln.d = ((unsigned __int128)1 << 122) + 99;
    p128("ln.a", (unsigned __int128)ln.a);
    p128("ln.b", ln.b);
    p128("ln.c", (unsigned __int128)ln.c);
    p128("ln.d", ln.d);

    // 128-bit atomics via libatomic
    unsigned __int128 init = (((unsigned __int128)0x0102030405060708ULL) << 64) | 0x1112131415161718ULL;
    atomic_store(&g_au, init);
    p128("aload", atomic_load(&g_au));
    p128("axchg", atomic_exchange(&g_au, init + 10));
    unsigned __int128 exp = init + 10;
    printf("cas1=%d ", atomic_compare_exchange_strong(&g_au, &exp, init + 20));
    p128("g_au", g_au);
    printf("cas2=%d ", atomic_compare_exchange_strong(&g_au, &exp, init + 30));
    p128("exp", exp);
    p128("fadd", __atomic_fetch_add(&g_au, ((unsigned __int128)1 << 64) + 5, __ATOMIC_SEQ_CST));
    p128("fsub", __atomic_sub_fetch(&g_au, 3, __ATOMIC_ACQ_REL));
    p128("fxor", __atomic_fetch_xor(&g_au, ((unsigned __int128)0xff << 64) | 0xf, __ATOMIC_SEQ_CST));
    p128("fnand", __atomic_nand_fetch(&g_au, ((unsigned __int128)0xffff << 64) | 0xff, __ATOMIC_ACQ_REL));

    g_as = -((__int128)1 << 70);
    p128("as_pre", (unsigned __int128)(g_as++));
    p128("as_inc", (unsigned __int128)g_as);
    g_as += ((__int128)1 << 70) + 42;
    p128("as_add", (unsigned __int128)g_as);

    // 128-bit overflow builtins & <stdckdint.h>
    const __int128 SMAX = (__int128)((~(unsigned __int128)0) >> 1);
    const __int128 SMIN = -SMAX - 1;
    const unsigned __int128 UMAX = ~(unsigned __int128)0;
    __int128 sr;
    unsigned __int128 ur;
    int64_t r64;
    volatile __int128 sa = SMAX, sb = 1, sc = SMIN, sd = -1;
    volatile unsigned __int128 ua = UMAX, ub = 1;
    printf("ov1=%d ", __builtin_add_overflow(sa, sb, &sr)); p128("sr1", (unsigned __int128)sr);
    printf("ov2=%d ", __builtin_sub_overflow(sc, sb, &sr)); p128("sr2", (unsigned __int128)sr);
    printf("ov3=%d ", __builtin_mul_overflow(sc, sd, &sr)); p128("sr3", (unsigned __int128)sr);
    printf("ov4=%d ", __builtin_mul_overflow(sc, sb, &sr)); p128("sr4", (unsigned __int128)sr);
    printf("ov5=%d ", __builtin_add_overflow(ua, ub, &ur)); p128("ur5", ur);
    printf("ov6=%d ", __builtin_sub_overflow(ub, ua, &ur)); p128("ur6", ur);
    printf("ov7=%d ", __builtin_add_overflow(sd, ub, &ur)); p128("ur7", ur);
    bool ov8 = __builtin_add_overflow(sa, sb, &r64);
    printf("ov8=%d:%lld\n", ov8, (long long)r64);
    printf("ovp=%d,%d,%d\n",
        __builtin_add_overflow_p(sa, sb, (__int128)0),
        __builtin_sub_overflow_p((unsigned __int128)0, ub, (__int128)0),
        __builtin_mul_overflow_p(ua, (unsigned __int128)2, (unsigned __int128)0));
    printf("ckd=%d ", ckd_mul(&ur, (unsigned __int128)1 << 64, ((unsigned __int128)1 << 64) - 1));
    p128("ckd_r", ur);
    return 0;
}
