// SysV x86-64 ABI and va_arg for __int128 / unsigned __int128: register pairs,
// stack spill leaving r9 free, 16-byte stack alignment, rax:rdx returns,
// aggregates, indirect calls, and variadic register/overflow paths.
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>

struct Box { __int128 x; };
struct Big { char tag; __int128 x; };
union Mix { unsigned __int128 u; double d; };

static unsigned __int128 mk(uint64_t hi, uint64_t lo) {
    return ((unsigned __int128)hi << 64) | (unsigned __int128)lo;
}

static void p128(const char *tag, unsigned __int128 v) {
    printf("%s=%016llx%016llx\n", tag, (unsigned long long)(v >> 64), (unsigned long long)v);
}

static __int128 sum3(__int128 a, __int128 b, __int128 c) {
    return a + b * 5 - c * 2;
}

static unsigned __int128 spill_mix(long a, long b, long c, long d, long e,
                                   unsigned __int128 s0, long f_r9,
                                   long s_odd, unsigned __int128 s1) {
    return (unsigned __int128)(a + b * 2 + c * 3 + d * 4 + e * 5 + f_r9 * 6 + s_odd * 7)
         + s0 + (s1 << 2);
}

static struct Box add_box(struct Box b, __int128 k) {
    b.x += k;
    return b;
}

static struct Big add_big(struct Big b, __int128 x, __int128 y, __int128 z, long r9) {
    b.tag++;
    b.x += x - y + z + r9;
    return b;
}

static union Mix flip_mix(union Mix m) {
    m.u ^= mk(0xdeadbeefcafebabeULL, 0x0123456789abcdefULL);
    return m;
}

static unsigned __int128 va_many(int n, ...) {
    va_list ap;
    va_start(ap, n);
    unsigned __int128 acc = 0;
    for (int i = 0; i < n; i++) {
        unsigned __int128 v = va_arg(ap, unsigned __int128);
        acc = (acc * 131) ^ v;
    }
    va_end(ap);
    return acc;
}

static unsigned __int128 va_edge(long a, long b, long c, long d, long e, ...) {
    va_list ap;
    va_start(ap, e);
    unsigned __int128 x = va_arg(ap, unsigned __int128);
    long r9v = va_arg(ap, long);
    long odd = va_arg(ap, long);
    struct Box bx = va_arg(ap, struct Box);
    va_end(ap);
    return (unsigned __int128)(a + b + c + d + e + r9v * 10 + odd * 100)
         + x + (unsigned __int128)bx.x;
}

int main(void) {
    unsigned __int128 u0 = mk(0x0123456789abcdefULL, 0xfedcba9876543210ULL);
    unsigned __int128 u1 = mk(0x1020304050607080ULL, 0x90a0b0c0d0e0f001ULL);
    unsigned __int128 u2 = mk(0x0011223344556677ULL, 0x8899aabbccddeeffULL);

    __int128 (*volatile fn)(__int128, __int128, __int128) = sum3;
    p128("sum3", (unsigned __int128)fn((__int128)u0, (__int128)u1, (__int128)u2));
    p128("spill", spill_mix(1, 2, 3, 4, 5, u0, 6, 7, u1));

    struct Box bx = { (__int128)u0 };
    p128("box", (unsigned __int128)add_box(bx, (__int128)u1).x);

    struct Big bg = { 'A', (__int128)u0 };
    struct Big rbg = add_big(bg, (__int128)u1, (__int128)u2, (__int128)u0, 99);
    printf("big_tag=%c ", rbg.tag);
    p128("big", (unsigned __int128)rbg.x);

    union Mix m = { .u = u0 };
    p128("mix", flip_mix(m).u);

    p128("va4", va_many(4, u0, u1, u2, u0 ^ u1));
    p128("va_edge", va_edge(1, 2, 3, 4, 5, u0, 77L, 88L, bx));
    return 0;
}
