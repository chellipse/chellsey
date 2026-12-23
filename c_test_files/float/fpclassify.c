// std: gnu17
#include <stdio.h>
#include <math.h>
#include <float.h>
#include <stdint.h>
#include <string.h>

// glibc's isnan/isinf/isfinite/isnormal/signbit/fpclassify macros
// expand to __builtin_isnan/__builtin_isinf_sign/__builtin_isfinite/
// __builtin_isnormal/__builtin_signbit/__builtin_fpclassify on modern
// gcc claims; these exercised the chellsey rejections found via cJSON.
static double bits64(uint64_t u) {
    double d;
    memcpy(&d, &u, sizeof d);
    return d;
}
static float bits32(uint32_t u) {
    float f;
    memcpy(&f, &u, sizeof f);
    return f;
}

int main(void) {
    double nan = bits64(0x7ff8000000000000ull);
    double inf = bits64(0x7ff0000000000000ull);
    double ninf = bits64(0xfff0000000000000ull);
    double sub = bits64(0x0008000000000000ull);
    double norm = 1.5;
    double zero = 0.0;

    printf("%d %d %d %d %d %d\n", isnan(nan), isnan(norm), isinf(inf), isinf(ninf), isinf(norm),
           __builtin_isinf_sign(ninf));
    printf("%d %d %d %d\n", isfinite(norm), isfinite(inf), isfinite(nan), __builtin_isfinite(zero));
    printf("%d %d %d %d\n", isnormal(norm), isnormal(sub), isnormal(zero), isnormal(inf));
    printf("%d %d %d %d %d %d\n", fpclassify(nan) == FP_NAN, fpclassify(inf) == FP_INFINITE,
           fpclassify(norm) == FP_NORMAL, fpclassify(sub) == FP_SUBNORMAL, fpclassify(zero) == FP_ZERO,
           fpclassify(-0.0) == FP_ZERO);
    printf("%d %d %d %d\n", __builtin_isnan(nan), __builtin_isinf_sign(inf), __builtin_isinf_sign(norm),
           __builtin_isinf_sign(ninf));

    float fnan = bits32(0x7fc00000u);
    float fsub = bits32(0x00400000u);
    printf("%d %d %d %d\n", isnan(fnan), fpclassify(fsub) == FP_SUBNORMAL,
           __builtin_isfinite(fnan), __builtin_isnormal(fsub));

    // _Float128 through the same builtins (libgcc compares).
    _Float128 qn = (_Float128)nan;
    _Float128 qi = (_Float128)inf;
    _Float128 qsub = (_Float128)sub;
    printf("%d %d %d %d\n", __builtin_isnan(qn), __builtin_isinf_sign(qi) == 1,
           __builtin_isfinite(qn) == 0, __builtin_isnormal(qsub) == 0);

    // _Float16: subnormal in half precision is normal as double.
    _Float16 hsub = (_Float16)sub;
    printf("%d %d\n", __builtin_isnormal(hsub) == 0, fpclassify(hsub) == FP_SUBNORMAL);
    return 0;
}
