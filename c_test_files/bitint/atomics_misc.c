// flags: -std=c23
// _BitInt in atomics (compound updates wrap at N bits), pointer
// arithmetic, shift counts, long double/_Float128 conversions, enums,
// conditionals, and volatile objects.
#include <stdio.h>

typedef unsigned _BitInt(5) u5;

int main(void) {
    _Atomic u5 a = 31;
    a++;
    printf("%d\n", (int)a);
    a += 40;
    printf("%d\n", (int)a);
    a -= 9;
    printf("%d\n", (int)a);
    _Atomic _BitInt(12) sa = -2048;
    sa |= 7;
    sa ^= 1;
    printf("%d\n", (int)sa);
    _Atomic _BitInt(100) w = 1;
    w <<= 98;
    w -= 1;
    printf("%llx\n", (unsigned long long)(w >> 40));
    _Atomic unsigned _BitInt(70) wu = 0;
    wu--;
    printf("%llx\n", (unsigned long long)(wu >> 10));

    int arr[10] = { 0, 1, 2, 3, 4, 5, 6, 7, 8, 9 };
    _BitInt(5) i = 3;
    int *p = arr + i;
    printf("%d %d %d\n", *p, arr[(u5)7], p[(_BitInt(100))2]);
    printf("%ld\n", (long)(&arr[9] - p));
    u5 neg = -(u5)3;
    printf("%d\n", (int)neg);
    int sh = 1 << (_BitInt(100))20;
    printf("%d\n", sh);

    long double ld = (unsigned _BitInt(128))-1;
    _Float128 q = (_BitInt(100))-12345678901234567890123wb;
    unsigned _BitInt(128) back = (unsigned _BitInt(128))1.5e38L;
    _BitInt(100) qb = (_BitInt(100))q;
    printf("%.4Le %lld %llx %lld\n", ld, (long long)(back >> 100),
           (unsigned long long)(back >> 64), (long long)(qb / 1000000000000));
    float f = (unsigned _BitInt(65))-1;
    printf("%.3e\n", (double)f);

    enum E { X = 3 } e = (u5)35;
    printf("%d %d\n", (int)e, (int)(_BitInt(9))(bool)7);
    int t = 1;
    printf("%d\n", (int)(t ? (u5)30 : 5));
    volatile _BitInt(37) v = -1;
    v += 2;
    printf("%lld\n", (long long)v);
    unsigned _BitInt(3) z = 0;
    for (int k = 0; k < 10; k++)
        z++;
    printf("%d\n", (int)z);
    return 0;
}
