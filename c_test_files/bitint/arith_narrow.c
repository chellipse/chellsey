// flags: -std=c23
// _BitInt(N <= 64) arithmetic: unsigned wraparound at N bits, signed
// values extended from bit N-1 for comparisons, right shifts, div/rem,
// widening and float conversions, switch, and the overflow builtins.
#include <stdio.h>

typedef unsigned _BitInt(5) u5;
typedef _BitInt(5) s5;
typedef unsigned _BitInt(37) u37;
typedef _BitInt(37) s37;
typedef _BitInt(12) s12;
typedef unsigned _BitInt(63) u63;

static u5 inc5(u5 x) { return x + 1; }
static s12 mid(s12 a, s12 b) { return (a + b) / 2; }
static u37 mul37(u37 a, u37 b) { return a * b; }
static long widen(s37 x) { return x; }
static unsigned long uwiden(u37 x) { return x; }

static const char *classify(s5 v) {
    switch (v) {
    case -16: return "min";
    case -1: return "minus one";
    case 0: return "zero";
    case 15: return "max";
    default: return "other";
    }
}

static int sw_unsigned(u5 v) {
    switch (v) {
    case 0: return 100;
    case 31: return 131;
    default: return (int)v;
    }
}

struct packed_ints { s5 a; u37 b; s12 c[3]; };

int main(void) {
    u5 a = 31;
    a++;
    printf("%d\n", (int)a);
    a = 0;
    a--;
    printf("%d\n", (int)a);
    a = 20;
    a += 20;
    printf("%d\n", (int)a);
    a *= 3;
    printf("%d\n", (int)a);
    a = 3;
    a -= 5;
    printf("%d %d\n", (int)a, (int)inc5(31));
    a = 7;
    a <<= 3;
    printf("%d\n", (int)a);
    printf("%d\n", (int)(u5)(a << 1));

    s5 s = -16;
    printf("%d %d %d\n", (int)s, (int)(s >> 1), (int)(s >> 4));
    printf("%d %d %d\n", s < 0, s < (s5)15, (s5)-1 < (s5)0);
    printf("%d %d\n", (int)(s / 3), (int)(s % 3));
    s = 15;
    printf("%d %d %d\n", (int)(s / -4), (int)(s % -4), (int)-s);
    printf("%s %s %s %s %s\n", classify(-16), classify(-1), classify(0), classify(15),
           classify(3));
    printf("%d %d %d\n", sw_unsigned(0), sw_unsigned(31), sw_unsigned(7));

    u37 big = 0;
    big--;
    printf("%llx %llx\n", (unsigned long long)big, (unsigned long long)(big >> 4));
    printf("%llx\n", (unsigned long long)mul37(0x1234567, 0x89abc));
    printf("%llx\n", (unsigned long long)(big + 2));
    printf("%d %d\n", big > 0x1000000000uwb, big == 0x1fffffffffuwb);
    s37 neg = -0x1000000000wb;
    printf("%ld %ld %lu\n", widen(neg), widen(neg >> 3), uwiden(big));
    printf("%lld %lld\n", (long long)(neg / 1000), (long long)(neg % 1000));
    printf("%d\n", neg < (s37)-1);

    s12 m = mid(-2048, 2046);
    printf("%d %d\n", (int)m, (int)mid(2047, -1));
    s12 arr[4] = { -2048, -1, 0, 2047 };
    long total = 0;
    for (int i = 0; i < 4; i++)
        total += arr[i] >> 2;
    printf("%ld\n", total);

    double d = (s37)-12345678901wb;
    float f = (u37)0x1fffffffffuwb;
    printf("%.1f %.1f\n", d, (double)f);
    s37 back = (s37)-987654321.75;
    u5 ub = (u5)30.9;
    printf("%lld %d\n", (long long)back, (int)ub);
    u63 top = (u63)9.0e18;
    printf("%llu %.1f\n", (unsigned long long)top, (double)top);

    unsigned _BitInt(1) bit = 1;
    bit++;
    printf("%d\n", (int)bit);
    bit = 1;
    printf("%d %d\n", bit == 1, (int)(bit + bit));

    u5 r;
    printf("%d", __builtin_add_overflow((u5)30, (u5)1, &r));
    printf(" %d", (int)r);
    printf(" %d", __builtin_add_overflow((u5)30, (u5)2, &r));
    printf(" %d", (int)r);
    s5 sr;
    printf(" %d", __builtin_sub_overflow(-10, 6, &sr));
    printf(" %d", (int)sr);
    printf(" %d", __builtin_sub_overflow(-10, 7, &sr));
    printf(" %d", (int)sr);
    printf(" %d", __builtin_mul_overflow(5, 3, &sr));
    printf(" %d", (int)sr);
    printf(" %d", __builtin_mul_overflow(4, 4, &sr));
    printf(" %d\n", (int)sr);
    int ir;
    int o = __builtin_add_overflow((s37)-1, (u37)5, &ir);
    printf("%d %d", o, ir);
    o = __builtin_mul_overflow((s37)-100000, (unsigned _BitInt(20))5, &ir);
    printf(" %d %d", o, ir);
    o = __builtin_mul_overflow((s37)-0x100000000wb, (u5)1, &ir);
    printf(" %d %d\n", o, ir);

    struct packed_ints p = { -3, 0x123456789uwb, { -1, 2, -2048 } };
    struct packed_ints *pp = &p;
    pp->a -= 13;
    pp->b *= 32;
    pp->c[2] -= 0;
    printf("%d %llx %d %d %d\n", (int)pp->a, (unsigned long long)pp->b, (int)pp->c[0],
           (int)pp->c[1], (int)pp->c[2]);
    printf("%zu\n", sizeof p);

    u37 *q = &p.b;
    *q = *q + 0x1000000000uwb;
    printf("%llx\n", (unsigned long long)p.b);

    _Bool truth = (u5)32;
    printf("%d %d\n", truth, (_Bool)(u5)33);
    return 0;
}
