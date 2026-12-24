// flags: -std=c23
// _BitInt(65..=128) arithmetic on the 128-bit representation: unsigned
// wraparound at N bits, signed values extended from bit N-1 for
// comparisons, right shifts, div/rem, conversions, switch, and the
// overflow builtins; 8-byte alignment in structs and arrays.
#include <stdio.h>

typedef unsigned _BitInt(65) u65;
typedef _BitInt(65) s65;
typedef unsigned _BitInt(100) u100;
typedef _BitInt(100) s100;
typedef _BitInt(127) s127;
typedef unsigned _BitInt(128) u128;
typedef _BitInt(128) s128;

static void hex(const char *tag, u128 v) {
    printf("%s=%016llx%016llx\n", tag, (unsigned long long)(v >> 64), (unsigned long long)v);
}

static u100 mul100(u100 a, u100 b) { return a * b; }
static s100 div100(s100 a, s100 b) { return a / b; }
static s100 rem100(s100 a, s100 b) { return a % b; }
static s65 neg65(s65 v) { return -v; }

static int sw(s100 v) {
    switch (v) {
    case -1: return 1;
    case 0x7ffffffffffffffffffffffffwb: return 2;
    case -0x8000000000000000000000000wb: return 3;
    case 0x10000000000000000wb: return 4;
    default: return 0;
    }
}

struct W { char c; u100 x; s65 y; };
struct V { s100 a[2]; char d; };

int main(void) {
    u65 a = 0;
    a--;
    hex("a", a);
    a++;
    hex("a+1", a);
    a = (u65)1 << 64;
    hex("bit64", a);
    hex("bit64<<1", (u65)(a << 1));
    hex("shr", a >> 63);

    s65 s = -((s65)1 << 63);
    s = s * 2;
    hex("smin", (u128)s);
    printf("%d %d %d\n", s < 0, s >> 64 == -1, s >> 63 == -2);
    hex("neg", (u128)neg65(-5));
    printf("%lld\n", (long long)(s / ((s65)1 << 60)));

    u100 m = mul100(0xffffffffffffffffuwb, 0x10000000000uwb);
    hex("mul", m);
    m = mul100(m, 0x1000000uwb);
    hex("mulwrap", m);
    s100 big = -0x7ffffffffffffffffffffffffwb;
    hex("div", (u128)div100(big, 7));
    hex("rem", (u128)rem100(big, 7));
    hex("udiv", (u128)((u100)big / 3));
    printf("%d %d %d\n", big < 0, big < -1, (u100)big > 0);

    printf("%d %d %d %d %d\n", sw(-1), sw(0x7ffffffffffffffffffffffffwb),
           sw(-0x8000000000000000000000000wb), sw((s100)1 << 64), sw(5));

    s127 t = (s127)-3 << 120;
    hex("t", (u128)t);
    hex("t>>100", (u128)(t >> 100));
    long l = t >> 120;
    printf("%ld\n", l);

    double d = (s100)-0x123456789abcdef0123wb;
    long double ld = (u100)0xfffffffffffffffffffffffffuwb;
    printf("%.6e %.6Le\n", d, ld);
    s100 fb = (s100)-1.5e25;
    u65 fu = (u65)3.0e19;
    hex("fb", (u128)fb);
    hex("fu", fu);

    u100 r;
    int o = __builtin_add_overflow((u100)0xfffffffffffffffffffffffffuwb, 1, &r);
    printf("%d ", o);
    hex("r", r);
    o = __builtin_mul_overflow((s100)1 << 98, 2, &r);
    printf("%d ", o);
    hex("r", r);
    s65 sr;
    o = __builtin_sub_overflow(-((s65)1 << 63), (s65)1 << 63, &sr);
    printf("%d ", o);
    hex("sr", (u128)sr);
    o = __builtin_sub_overflow(-((s65)1 << 63), ((s65)1 << 63) + 1, &sr);
    printf("%d ", o);
    hex("sr", (u128)sr);

    struct W w = { 1, 0x123456789abcdef012345678uwb, -2 };
    struct V v = { { -1, 1 }, 3 };
    printf("%zu %zu %zu %zu\n", sizeof w, _Alignof(struct W), sizeof v, _Alignof(struct V));
    printf("%zu %zu\n", __builtin_offsetof(struct W, x), __builtin_offsetof(struct W, y));
    w.x += w.y;
    hex("w.x", w.x);
    v.a[1] <<= 99;
    hex("v.a1", (u128)v.a[1]);
    u100 *p = &w.x;
    *p >>= 4;
    hex("w.x", w.x);
    s128 x128 = (s128)w.y * w.x;
    u128 y128 = (u128)x128 + 1;
    hex("x128", (u128)x128);
    hex("y128", y128);
    return 0;
}
