// std: c23
// _Float128 (IEEE binary128) via libgcc helpers: arithmetic,
// comparisons, conversions in all directions, static initializers,
// literals (decimal and hex), varargs, and bit patterns.
#define __STDC_WANT_IEC_60559_TYPES_EXT__ 1
#include <float.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

extern int strfromf128(char *dest, size_t size, const char *format, _Float128 f);

static _Float128 sg = 1.5q;
static __float128 sh = 2.25f128;

static double sum128(int n, ...) {
    va_list ap;
    va_start(ap, n);
    _Float128 s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, _Float128);
    va_end(ap);
    return (double)s;
}

static _Float128 mul(_Float128 a, _Float128 b) { return a * b; }

static void hex128(_Float128 x) {
    unsigned char b[16];
    memcpy(b, &x, 16);
    for (int i = 0; i < 16; i++)
        printf("%02x", b[i]);
    printf("\n");
}

int main(void) {
    _Float128 a = 1.5q, b = 2.25q;
    float f = 0.5f;
    double d = 0.25;
    long double ld = 0x1p-3L;
    int fails = 0;
    if ((double)(a + b) != 3.75 || (double)(a * b) != 3.375 || (double)(b / a) != 1.5
        || (double)(-a) != -1.5 || (double)(a - b) != -0.75)
        fails += 1;
    if (!(a < b) || !(a <= b) || !(b > a) || !(b >= a) || !(a == 1.5q) || !(a != b))
        fails += 2;
    if (a > b || a >= b || b < a || b <= a || a == b || a != 1.5q)
        fails += 4;
    if ((double)sg != 1.5 || (double)sh != 2.25 || (double)mul(a, b) != 3.375)
        fails += 8;
    if ((int)(a + 40) != 41 || (long long)(b * 4) != 9 || (unsigned long)(a + 1) != 2UL)
        fails += 16;
    if ((double)(f + a) != 2.0 || (double)(d + b) != 2.5 || (double)(ld + a) != 1.625
        || (double)(long double)a != 1.5 || (double)(float)b != 2.25)
        fails += 32;
    if (sum128(3, 1.5q, 2.25q, 0.25q) != 4.0 || sum128(1, 7.5q) != 7.5)
        fails += 64;
    if (sizeof(_Float128) != 16 || _Alignof(_Float128) != 16
        || FLT128_MANT_DIG != 113 || FLT128_MAX_EXP != 16384)
        fails += 128;
    if (_Generic(a, _Float128: 1, default: 0) != 1
        || _Generic(a, long double: 1, default: 0) != 0)
        fails += 256;
    char buf[64];
    int n = strfromf128(buf, sizeof buf, "%f", 1.5q);
    if (n != 8 || strcmp(buf, "1.500000") != 0)
        fails += 512;
    hex128(1.5q);
    hex128(0.1q);
    hex128(0x1.fffffffffffffffffffffffffffp1q);
    printf("fails=%d\n", fails);
    return fails != 0;
}
