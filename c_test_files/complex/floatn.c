// flags: -std=c23
#define __STDC_WANT_IEC_60559_TYPES_EXT__ 1
#include <complex.h>
#include <tgmath.h>

static _Complex _Float32 f32(_Float32 x) { return __builtin_complex(x, 2.0f32); }
static _Float64 _Complex f64(_Float64 x) { return __builtin_complex(x, 2.0f64); }
static _Complex _Float128 f128(_Float128 x) { return __builtin_complex(x, 2.0f128); }

static_assert(sizeof(_Complex _Float32) == 2 * sizeof(_Float32));
static_assert(sizeof(_Complex _Float64) == 2 * sizeof(_Float64));
static_assert(sizeof(_Complex _Float128) == 2 * sizeof(_Float128));

int main(void) {
    _Complex _Float32 a = f32(3.0f32);
    _Complex _Float64 b = f64(3.0f64);
    _Complex _Float128 c = f128(3.0f128);
    return crealf32(a) != 3 || cimagf64(b) != 2 || cimagf128(c) != 2
        || c * c != __builtin_complex(5.0f128, 12.0f128) || c / c != 1;
}
