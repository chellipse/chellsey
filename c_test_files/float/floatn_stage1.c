// std: c23
// IEC 60559 types _Float32/_Float64/_Float32x/_Float64x: distinct
// types (sizeof/_Generic/compatibility) sharing float/double/long
// double representation, with f32/f64/f32x/f64x literal suffixes.
#define __STDC_WANT_IEC_60559_TYPES_EXT__ 1
#include <float.h>
#include <stdio.h>
#include <string.h>

static _Float32 sf32 = 1.5f32;
static _Float64 sf64 = 2.5f64;

#define T(x) _Generic((x), float: "float", double: "double", \
    long double: "longdouble", _Float32: "_Float32", _Float64: "_Float64", \
    _Float32x: "_Float32x", _Float64x: "_Float64x", default: "?")

static _Float32 add32(_Float32 a, _Float32 b) { return a + b; }
static _Float64x scale64x(_Float64x a, int n) { return a * n; }

int main(void) {
    _Float32 a = 1.5f32;
    _Float64 b = 2.5f64;
    _Float32x c = 3.5f32x;
    _Float64x d = 4.5f64x;
    float f = 1.0f;
    double dd = 2.0;
    long double ld = 3.0L;
    int fails = 0;
    if (strcmp(T(a), "_Float32") || strcmp(T(b), "_Float64") || strcmp(T(c), "_Float32x")
        || strcmp(T(d), "_Float64x"))
        fails += 1;
    if (strcmp(T(a + a), "_Float32") || strcmp(T(a + f), "_Float32")
        || strcmp(T(a + dd), "double") || strcmp(T(b + b), "_Float64")
        || strcmp(T(b + ld), "longdouble") || strcmp(T(c + b), "_Float64")
        || strcmp(T(d + d), "_Float64x") || strcmp(T(d + ld), "longdouble")
        || strcmp(T(c + d), "_Float64x") || strcmp(T(a + b), "_Float64")
        || strcmp(T(f + b), "_Float64") || strcmp(T(a + c), "_Float32x")
        || strcmp(T(dd + b), "_Float64") || strcmp(T(dd + c), "double")
        || strcmp(T(dd + d), "_Float64x") || strcmp(T(f + c), "_Float32x"))
        fails += 2;
    if (sizeof(_Float32) != 4 || sizeof(_Float64) != 8 || sizeof(_Float32x) != 8
        || sizeof(_Float64x) != 16 || _Alignof(_Float64x) != 16)
        fails += 4;
    if ((double)a != 1.5 || (double)b != 2.5 || (double)c != 3.5 || (double)d != 4.5)
        fails += 8;
    if (add32(a, a) != 3.0f32 || scale64x(d, 2) != 9.0f64x)
        fails += 16;
    if (sf32 != 1.5f32 || sf64 != 2.5f64)
        fails += 32;
    if (FLT32_MAX != 3.40282346638528859811704183484516925e+38F32
        || FLT64_MANT_DIG != 53 || FLT32X_DIG != 15 || FLT64X_MANT_DIG != 64)
        fails += 64;
    if (_Generic(a, float: 1, default: 0) != 0)
        fails += 128;
    printf("fails=%d\n", fails);
    return fails != 0;
}
