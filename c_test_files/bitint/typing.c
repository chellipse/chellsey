// flags: -std=c23
// _BitInt(N) typing (N3220 6.2.5, 6.3.1.1, 6.3.1.8, 6.4.4.1): wb/uwb
// literal types, no integer promotions, usual arithmetic conversions by
// rank (a standard type outranks a bit-precise one of the same width),
// sizeof/alignof, and _Generic distinctness.
#include <stdio.h>

#define T(x) _Generic((x), \
    int: "int", unsigned: "unsigned", long: "long", unsigned long: "ulong", \
    long long: "llong", unsigned long long: "ullong", \
    __int128: "int128", unsigned __int128: "uint128", \
    _BitInt(2): "b2", _BitInt(3): "b3", _BitInt(4): "b4", _BitInt(8): "b8", \
    _BitInt(9): "b9", unsigned _BitInt(1): "ub1", unsigned _BitInt(2): "ub2", \
    unsigned _BitInt(8): "ub8", _BitInt(32): "b32", unsigned _BitInt(32): "ub32", \
    _BitInt(33): "b33", _BitInt(64): "b64", unsigned _BitInt(64): "ub64", \
    _BitInt(65): "b65", _BitInt(100): "b100", _BitInt(128): "b128", \
    unsigned _BitInt(128): "ub128", default: "other")

typedef unsigned _BitInt(7) u7;
enum { W = 12 };

struct S1 { char c; _BitInt(100) x; };
struct S2 { char c; _BitInt(17) x; };
struct S3 { char c; unsigned _BitInt(65) x[2]; };

int main(void) {
    _BitInt(4) a = 3;
    unsigned _BitInt(8) ub = 1;
    _BitInt(32) b32 = 1;
    unsigned _BitInt(32) ub32 = 1;
    unsigned _BitInt(64) ub64 = 1;
    _BitInt(128) b128 = 1;
    _BitInt(W) w = 5;
    _BitInt(sizeof(int) * 8 + 1) b33 = 7;
    signed _BitInt(9) s9 = -200;
    u7 seven = 100;

    puts(T(0wb)); puts(T(1wb)); puts(T(2wb)); puts(T(-1wb)); puts(T(127wb));
    puts(T(128wb)); puts(T(0uwb)); puts(T(1uwb)); puts(T(2uwb)); puts(T(255uwb));
    puts(T(0xFFFFFFFFFFFFFFFFuwb)); puts(T(0xFFFFFFFFFFFFFFFFwb));
    puts(T(0x7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFwb));
    puts(T(0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFuwb));
    puts(T(1'000wb)); puts(T(0b101uwb)); puts(T(017WB)); puts(T(1wbu)); puts(T(1UWB));

    puts(T(a)); puts(T(+a)); puts(T(-a)); puts(T(~a)); puts(T(a + a));
    puts(T(a + 1)); puts(T(a << 1)); puts(T(1 << a)); puts(T(a == a));
    puts(T((a, a))); puts(T(a++)); puts(T(--a)); puts(T(a ? a : 1)); puts(T(!a));
    puts(T(ub + 1)); puts(T(ub32 + 1)); puts(T(b32 + 1u)); puts(T(ub64 + 1L));
    puts(T(b128 + (__int128)1)); puts(T(b128 + (unsigned __int128)1));
    puts(T(ub32 + b32)); puts(T((char)1 + a)); puts(T(b33 + 1u)); puts(T(b33 + 1L));
    puts(T(ub64 + b128)); puts(T(a + ub)); puts(T(a + 1wb)); puts(T(s9 + ub));
    puts(T(seven)); puts(T(w)); puts(T(b33));
    puts(T((_BitInt(65))1 + 1ull)); puts(T((unsigned _BitInt(64))1 + 1ll));

    printf("%zu %zu %zu %zu %zu\n", sizeof(_BitInt(2)), sizeof(_BitInt(9)),
           sizeof(_BitInt(17)), sizeof(_BitInt(33)), sizeof(_BitInt(65)));
    printf("%zu %zu %zu %zu %zu\n", _Alignof(_BitInt(2)), _Alignof(_BitInt(16)),
           _Alignof(_BitInt(32)), _Alignof(_BitInt(64)), _Alignof(_BitInt(65)));
    printf("%zu %zu %zu\n", sizeof(unsigned _BitInt(1)), sizeof(_BitInt(128)),
           _Alignof(unsigned _BitInt(128)));
    printf("%zu %zu %zu %zu %zu %zu\n", sizeof(struct S1), _Alignof(struct S1),
           sizeof(struct S2), _Alignof(struct S2), sizeof(struct S3), _Alignof(struct S3));
    printf("%zu %zu\n", sizeof(1wb), sizeof(0xFFFFFFFFFFFFFFFFFFuwb));

    printf("%d %d %d %d %d\n", (int)a, (int)ub, (int)w, (int)b33, (int)s9);
    printf("%d %d\n", (int)seven, (int)(seven + seven));
    printf("%d\n", (int)((unsigned _BitInt(3))-1 >> 1));
    return 0;
}
