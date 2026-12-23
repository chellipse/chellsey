// std: gnu23
// Generic and C23 bit builtins, __builtin_classify_type, object-size queries,
// __builtin_constant_p, and aligned alloca on __int128 / unsigned __int128.
#include <stdint.h>
#include <stdio.h>

static void p128(const char *tag, unsigned __int128 v) {
    printf("%s=%016llx%016llx\n", tag, (unsigned long long)(v >> 64), (unsigned long long)v);
}

static unsigned __int128 mk(uint64_t hi, uint64_t lo) {
    return ((unsigned __int128)hi << 64) | (unsigned __int128)lo;
}

// Constant-folded generic & C23 bit builtins on 128-bit operands
_Static_assert(__builtin_clzg((unsigned __int128)0, 99) == 99, "clzg 0");
_Static_assert(__builtin_clzg((unsigned __int128)1) == 127, "clzg 1");
_Static_assert(__builtin_clzg((unsigned __int128)1 << 64) == 63, "clzg hi");
_Static_assert(__builtin_clzg((unsigned __int128)1 << 127) == 0, "clzg top");
_Static_assert(__builtin_ctzg((unsigned __int128)0, 77) == 77, "ctzg 0");
_Static_assert(__builtin_ctzg((unsigned __int128)1) == 0, "ctzg 1");
_Static_assert(__builtin_ctzg((unsigned __int128)1 << 64) == 64, "ctzg hi");
_Static_assert(__builtin_ctzg((unsigned __int128)1 << 127) == 127, "ctzg top");
_Static_assert(__builtin_popcountg(((unsigned __int128)0x5555ULL << 64) | 0x3333ULL) == 16, "pop");
_Static_assert(__builtin_parityg(((unsigned __int128)0x7ULL << 64) | 0x3ULL) == 1, "par");
_Static_assert(__builtin_clrsbg((__int128)0) == 127, "clrsb 0");
_Static_assert(__builtin_clrsbg((__int128)-1) == 127, "clrsb -1");
_Static_assert(__builtin_clrsbg((__int128)-2) == 126, "clrsb -2");
_Static_assert(__builtin_clrsbg(-((__int128)1 << 126)) == 1, "clrsb -2^126");
_Static_assert(__builtin_ffsg((__int128)0) == 0, "ffsg 0");
_Static_assert(__builtin_ffsg((__int128)1 << 80) == 81, "ffsg 80");
_Static_assert(__builtin_stdc_leading_zeros((unsigned __int128)0) == 128, "lz 0");
_Static_assert(__builtin_stdc_leading_ones(~(unsigned __int128)0) == 128, "lo all");
_Static_assert(__builtin_stdc_trailing_zeros((unsigned __int128)0) == 128, "tz 0");
_Static_assert(__builtin_stdc_trailing_ones(~(unsigned __int128)0) == 128, "to all");
_Static_assert(__builtin_stdc_count_ones(~(unsigned __int128)0) == 128, "co all");
_Static_assert(__builtin_stdc_count_zeros((unsigned __int128)0) == 128, "cz 0");
_Static_assert(__builtin_stdc_has_single_bit((unsigned __int128)1 << 99) == 1, "single");
_Static_assert(__builtin_stdc_bit_width((unsigned __int128)1 << 99) == 100, "bw");
_Static_assert(__builtin_stdc_bit_floor(((unsigned __int128)3 << 90)) == ((unsigned __int128)1 << 91), "bf");
_Static_assert(__builtin_stdc_bit_ceil(((unsigned __int128)1 << 90) + 1) == ((unsigned __int128)1 << 91), "bc");
_Static_assert(__builtin_stdc_rotate_left((unsigned __int128)1, 65) == ((unsigned __int128)1 << 65), "rol");
_Static_assert(__builtin_stdc_rotate_right((unsigned __int128)1, 1) == ((unsigned __int128)1 << 127), "ror");

// __builtin_classify_type on __int128 types
_Static_assert(__builtin_classify_type((__int128)0) == 1, "classify s128");
_Static_assert(__builtin_classify_type((unsigned __int128)0) == 1, "classify u128");
_Static_assert(__builtin_classify_type(__int128) == 1, "classify type s128");
_Static_assert(__builtin_classify_type(unsigned __int128) == 1, "classify type u128");
_Static_assert(__builtin_classify_type((_Complex __int128)0) == 9, "classify c128");

struct Wrap { int head; __int128 arr[3]; };

static inline __attribute__((always_inline)) size_t query_bos(const void *p) {
    return __builtin_object_size(p, 1);
}

static inline __attribute__((always_inline)) int probe_const128(__int128 x) {
    return __builtin_constant_p(x);
}

int main(void) {
    unsigned __int128 uvals[] = {
        0,
        1,
        mk(0, 0x8000000000000000ULL),
        mk(1, 0),
        mk(0x0010000000000000ULL, 0x0000000000000008ULL),
        mk(0x8000000000000000ULL, 0),
        ~(unsigned __int128)0,
    };
    for (int i = 0; i < 7; i++) {
        volatile unsigned __int128 vu = uvals[i];
        unsigned __int128 u = vu;
        printf("u%d: clz=%d ctz=%d pop=%d par=%d lz=%u lo=%u tz=%u to=%u "
               "flo=%u flz=%u fto=%u ftz=%u cz=%u co=%u sb=%d bw=%u\n",
            i,
            __builtin_clzg(u, -1),
            __builtin_ctzg(u, -1),
            __builtin_popcountg(u),
            __builtin_parityg(u),
            __builtin_stdc_leading_zeros(u),
            __builtin_stdc_leading_ones(u),
            __builtin_stdc_trailing_zeros(u),
            __builtin_stdc_trailing_ones(u),
            __builtin_stdc_first_leading_one(u),
            __builtin_stdc_first_leading_zero(u),
            __builtin_stdc_first_trailing_one(u),
            __builtin_stdc_first_trailing_zero(u),
            __builtin_stdc_count_zeros(u),
            __builtin_stdc_count_ones(u),
            __builtin_stdc_has_single_bit(u),
            __builtin_stdc_bit_width(u));
        p128("  bf", __builtin_stdc_bit_floor(u));
        if (u <= ((unsigned __int128)1 << 127))
            p128("  bc", __builtin_stdc_bit_ceil(u));
        volatile int rot = 13 + i * 17;
        p128("  rol", __builtin_stdc_rotate_left(u, rot));
        p128("  ror", __builtin_stdc_rotate_right(u, rot));
    }

    const __int128 SMAX = (__int128)((~(unsigned __int128)0) >> 1);
    const __int128 SMIN = -SMAX - 1;
    __int128 svals[] = { 0, 1, -1, -2, (__int128)1 << 64, -((__int128)1 << 64), SMAX, SMIN };
    for (int i = 0; i < 8; i++) {
        volatile __int128 vs = svals[i];
        __int128 s = vs;
        printf("s%d: clrsb=%d ffs=%d\n", i, __builtin_clrsbg(s), __builtin_ffsg(s));
    }

    struct Wrap w = { 0 };
    size_t q = query_bos(&w.arr[1]);
    volatile __int128 rt_v = 42;
#ifdef __OPTIMIZE__
    int q_ok = (q == 32);
#else
    int q_ok = (q == (size_t)-1);
#endif
    int cp_ok = (probe_const128((__int128)42) >= 0) && (probe_const128(rt_v) == 0);
    printf("bos=%zu,%zu,%d\n",
        __builtin_object_size(&w.arr[0], 0),
        __builtin_object_size(&w.arr[1], 1),
        q_ok);
    printf("cp=%d,%d\n", __builtin_constant_p((__int128)1 << 80), cp_ok);

    unsigned __int128 *ap = __builtin_alloca_with_align(sizeof(unsigned __int128), 128);
    *ap = mk(0x1234ULL, 0x5678ULL);
    printf("alloca_aligned=%d ", ((uintptr_t)ap % 16) == 0);
    p128("ap", *ap);
    return 0;
}
