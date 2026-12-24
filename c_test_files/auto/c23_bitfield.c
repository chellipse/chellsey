// flags: -std=c23
// C23 `auto` inferred from bit-fields matches GCC's N-bit bit-field integer
// types: container sizes/alignments, _Generic distinctness, integer promotion
// below 32 bits, modular wrapping on unsigned bit-precise types, and wide
// (>32-bit) arithmetic without promotion.
#include <stdio.h>

struct S {
    bool b1 : 1;
    unsigned u1 : 1;
    unsigned u5 : 5;
    int s5 : 5;
    unsigned u8 : 8;
    unsigned u9 : 9;
    unsigned u16 : 16;
    unsigned u17 : 17;
    unsigned u32 : 32;
    unsigned long long u40 : 40;
    long long s40 : 40;
    unsigned long long u64 : 64;
};

int main(void) {
    struct S s = {
        1, 1, 13, -3, 200, 300, 40000, 70000, 100000,
        (1ULL << 39) + 5, -(1LL << 38), 1ULL << 63
    };
    auto ab1 = s.b1;
    auto au1 = s.u1;
    auto au5 = s.u5;
    auto as5 = s.s5;
    auto au8 = s.u8;
    auto au9 = s.u9;
    auto au16 = s.u16;
    auto au17 = s.u17;
    auto au32 = s.u32;
    auto au40 = s.u40;
    auto as40 = s.s40;
    auto au64 = s.u64;

    printf("sz=%zu,%zu,%zu,%zu,%zu,%zu,%zu,%zu,%zu,%zu,%zu,%zu\n",
           sizeof(ab1), sizeof(au1), sizeof(au5), sizeof(as5),
           sizeof(au8), sizeof(au9), sizeof(au16), sizeof(au17),
           sizeof(au32), sizeof(au40), sizeof(as40), sizeof(au64));
    printf("al=%zu,%zu,%zu,%zu,%zu\n",
           alignof(typeof(au5)), alignof(typeof(au9)),
           alignof(typeof(au17)), alignof(typeof(au40)),
           alignof(typeof(as40)));
    printf("gen=%d,%d,%d,%d,%d,%d,%d\n",
           _Generic(ab1, bool: 1, default: 0),
           _Generic(au5, unsigned char: 1, unsigned int: 2, default: 0),
           _Generic(as5, signed char: 1, int: 2, default: 0),
           _Generic(au8, unsigned char: 1, default: 0),
           _Generic(au16, unsigned short: 1, default: 0),
           _Generic(au32, unsigned int: 1, default: 0),
           _Generic(au64, unsigned long long: 1, default: 0));

    // Pointer write, compound assignment, and increment wrap at bit width.
    auto p5 = &au5;
    *p5 = 100u;
    unsigned w1 = au5;
    au5 += 31u;
    unsigned w2 = au5;
    ++au5;
    unsigned w3 = au5;
    printf("u5=%u,%u,%u promo=%zu,%d\n", w1, w2, w3, sizeof(+au5), (int)(as5 + 1));

    // Wide (>32-bit) unsigned bit-precise arithmetic wraps modulo 2^40.
    au40 = (1ULL << 40) - 2ULL;
    auto sum40 = au40 + 5u;
    auto neg40 = -as40;
    printf("u40=%llu,%zu s40=%lld,%zu\n",
           (unsigned long long)sum40, sizeof(sum40),
           (long long)neg40, sizeof(neg40));

    // Float <-> bit-precise conversion (in-range, UB-free).
    double d = (double)au5 + (double)as5;
    au9 = (typeof(au9))500.75;
    printf("flt=%.1f,%u\n", d, (unsigned)au9);
    return 0;
}
