// std: c23
// _Float16: binary16 storage, float arithmetic with excess precision
// (FLT_EVAL_METHOD 0), narrowing only on store/pass/return.
#define __STDC_WANT_IEC_60559_TYPES_EXT__ 1
#include <float.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

static _Float16 sg = 1.5f16;

static double sum16(int n, ...) {
    va_list ap;
    va_start(ap, n);
    _Float16 s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, _Float16);
    va_end(ap);
    return (double)s;
}

static _Float16 add16(_Float16 a, _Float16 b) { return a + b; }

int main(void) {
    _Float16 a = 1.5f16, b = 2.25f16;
    _Float16 big = 65504.0f16;
    int fails = 0;
    if (sizeof(_Float16) != 2 || _Alignof(_Float16) != 2)
        fails += 1;
    if ((double)a != 1.5 || (double)b != 2.25 || (double)sg != 1.5)
        fails += 2;
    if ((double)(a + b) != 3.75 || (double)(a * b) != 3.375 || (double)(-a) != -1.5)
        fails += 4;
    /* excess precision in evaluation, narrowed on store */
    if ((double)(big + big) != 131008.0)
        fails += 8;
    _Float16 stored = big + big;
    if ((double)stored < 1e30)
        fails += 16; /* narrowed on store: overflowed to infinity */
    stored = big;
    if ((double)stored != 65504.0)
        fails += 32;
    if (_Generic(a + a, _Float16: 1, default: 0) != 1
        || _Generic(a + 1.0f, _Float16: 1, default: 0) != 0
        || _Generic(a + 1.0, _Float16: 1, default: 0) != 0)
        fails += 64;
    if (a < b ? 0 : 1 || a == 1.5f16 ? 0 : 1 || a != b ? 0 : 1)
        fails += 128;
    if (sum16(3, 1.5f16, 2.25f16, 0.25f16) != 4.0)
        fails += 256;
    if ((double)add16(a, b) != 3.75)
        fails += 512;
    if (FLT16_MANT_DIG != 11 || FLT16_MAX_EXP != 16)
        fails += 1024;
    unsigned char bytes[2];
    _Float16 h = 1.5f16;
    memcpy(bytes, &h, 2);
    if (bytes[0] != 0x00 || bytes[1] != 0x3E)
        fails += 2048;
    printf("fails=%d\n", fails);
    return fails != 0;
}
