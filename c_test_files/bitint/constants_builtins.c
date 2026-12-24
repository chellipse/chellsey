// flags: -std=c23
// _BitInt(N <= 128) in constant expressions and static initializers, the
// overflow and C23 bit builtins (<stdckdint.h>, <stdbit.h>), and
// bit-fields of _BitInt type (whose value promotes to the declared type).
#include <stdbit.h>
#include <stdckdint.h>
#include <stdio.h>

typedef unsigned _BitInt(12) u12;
typedef _BitInt(100) s100;
typedef unsigned _BitInt(100) u100;

#define T(x) _Generic((x), int: "int", unsigned: "unsigned", _BitInt(3): "b3", \
    _BitInt(8): "b8", unsigned _BitInt(35): "ub35", \
    unsigned _BitInt(40): "ub40", unsigned _BitInt(70): "ub70", \
    unsigned _BitInt(100): "ub100", _BitInt(5): "b5", default: "other")

static u12 su = 4095uwb + 1uwb;
static s100 sb = -((s100)1 << 98);
static unsigned _BitInt(70) arr[3] = { 1, (unsigned _BitInt(70))-1, 0x3fffffffffffffffffuwb };
static const _BitInt(7) c7 = -64;
static struct { char c; s100 x; u12 y; } rec = { 'r', 0x123456789abcdef0123456789wb, 0xfffuwb };
_Static_assert((u12)4096 == 0, "unsigned wrap");
_Static_assert((_BitInt(5))-16 < 0, "signed");
_Static_assert((unsigned _BitInt(3))-1 == 7, "unsigned from negative");
_Static_assert(sizeof(char[(unsigned _BitInt(3))9]) == 1, "array bound");
_Static_assert(0xffffffffffffffffffffffffffffffffuwb + 1 == 0, "128-bit wrap");
_Static_assert((s100)-1 >> 99 == -1, "arithmetic shift");
_Static_assert(((u100)1 << 99) / 3 == 0x2aaaaaaaaaaaaaaaaaaaaaaaauwb, "division");
constexpr _BitInt(20) ce = 1000wb * 3;
enum { E = (int)((u12)0x1234 >> 4) };

struct BF {
    _BitInt(8) a : 3;
    unsigned _BitInt(40) b : 35;
    unsigned _BitInt(100) c : 70;
    _BitInt(5) d : 5;
    unsigned _BitInt(40) e : 40;
    _BitInt(8) f : 1;
};
static struct BF gbf = { -2, 0x7ffffffffuwb, (unsigned _BitInt(100))1 << 69, -16, 3, -1 };

static int sw(u12 v) {
    switch (v) {
    case (u12)-1: return 1;
    case 0x800uwb: return 2;
    case (u12)4097: return 3;
    default: return 0;
    }
}

int main(void) {
    printf("%d %d %d %d %d\n", (int)su, (int)(sb >> 90), (int)c7, (int)ce, E);
    printf("%llx %llx %llx\n", (unsigned long long)arr[0], (unsigned long long)(arr[1] >> 6),
           (unsigned long long)(arr[2] >> 8));
    printf("%c %llx %llx %d\n", rec.c, (unsigned long long)(rec.x >> 36),
           (unsigned long long)rec.x, (int)rec.y);
    printf("%d %d %d %d\n", sw(4095), sw(2048), sw(1), sw(7));

    u12 x = 0x0A5;
    printf("%d %d %d %d %d %d\n", (int)stdc_count_ones(x), (int)stdc_leading_zeros(x),
           (int)stdc_trailing_zeros(x), (int)stdc_bit_width(x), (int)stdc_bit_floor(x),
           (int)stdc_bit_ceil(x));
    printf("%d %d %d\n", (int)stdc_first_leading_one(x), (int)stdc_has_single_bit(x),
           (int)stdc_leading_ones((u12)0xf00));
    u100 y = (u100)1 << 80;
    printf("%d %d %d %d\n", (int)stdc_leading_zeros(y), (int)stdc_trailing_zeros(y),
           (int)stdc_count_ones(y), (int)stdc_bit_width(y));
    printf("%d %d %d %d\n", __builtin_popcountg(x), __builtin_clzg(x), __builtin_ctzg(y),
           __builtin_parityg(x));
    printf("%d %d\n", __builtin_clzg((u12)0, -1), __builtin_ffsg((_BitInt(9))-256));

    u12 r;
    bool o = ckd_add(&r, (u12)4000, (u12)100);
    printf("%d %d", o, (int)r);
    o = ckd_mul(&r, 64, 64);
    printf(" %d %d", o, (int)r);
    s100 big;
    o = ckd_sub(&big, (s100)1 << 98, -((s100)1 << 98));
    printf(" %d %lld", o, (long long)(big >> 90));
    o = ckd_add(&big, 5wb, 7);
    printf(" %d %d\n", o, (int)big);
    printf("%d %d\n", __builtin_add_overflow_p((u12)4000, 96, (u12)0),
           __builtin_mul_overflow_p((_BitInt(9))100, 3, (_BitInt(9))0));

    struct BF s = { 1, 2, 3, 4, 5, 0 };
    puts(T(s.a)); puts(T(s.a + s.a)); puts(T(+s.a)); puts(T(s.a + 1)); puts(T(s.b));
    puts(T(s.b + 1)); puts(T(s.c)); puts(T(s.d)); puts(T(s.e)); puts(T(s.f));
    puts(T((0, s.a))); puts(T(1 ? s.a : s.a)); puts(T(s.a = 1)); puts(T(s.b++));
    puts(T(s.b += 1));
    auto ax = s.a;
    auto ay = s.b;
    auto az = (0, s.c);
    puts(T(ax)); puts(T(ay)); puts(T(az));
    printf("%zu %zu %zu %zu\n", sizeof ax, sizeof az, sizeof(s.c + 0), sizeof(struct BF));
    printf("%d %d\n", (int)stdc_leading_zeros(s.b), (int)stdc_bit_width(s.b + 0));

    s.a = 3;
    s.a = s.a + 0;
    s.b = 0;
    s.b--;
    s.c = (unsigned _BitInt(100))-1;
    s.e += 0xffffffffffuwb;
    s.f = -1;
    printf("%d %llx %llx %llx %d\n", (int)s.a, (unsigned long long)s.b,
           (unsigned long long)(s.c >> 6), (unsigned long long)s.e, (int)s.f);
    printf("%d %llx %llx %d %llx %d\n", (int)gbf.a, (unsigned long long)gbf.b,
           (unsigned long long)(gbf.c >> 64), (int)gbf.d, (unsigned long long)gbf.e, (int)gbf.f);
    gbf.b++;
    gbf.d >>= 1;
    printf("%llx %d %d\n", (unsigned long long)gbf.b, (int)gbf.d, gbf.f < 0);
    return 0;
}
