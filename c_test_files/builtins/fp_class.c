// std: gnu17

#include <stdio.h>

#define SHOW(x) do { \
    __auto_type f = (x); \
    printf("%d %d %d %d %d %d\n", __builtin_isnan(f), __builtin_isinf(f), \
           __builtin_isinf_sign(f), __builtin_isfinite(f), __builtin_isnormal(f), \
           __builtin_fpclassify(11, 22, 33, 44, 55, f)); \
} while (0)

_Static_assert(__builtin_isnan(__builtin_nan("")), "nan");
_Static_assert(__builtin_fpclassify(9, 8, 7, 6, 5, -0.0L) == 5, "zero");

int main(void) {
    volatile float f = 0x1p-149f;
    volatile double d = -__builtin_inf();
    volatile long double l = -0.0L;
    volatile _Float128 q = 0x1p-16494f128;
    volatile _Float16 h = 0x1p-24f16;
    volatile double nan = __builtin_nan("");
    SHOW(f);
    SHOW(d);
    SHOW(l);
    SHOW(q);
    SHOW(h);
    SHOW(nan);
    SHOW(1.0L);
    printf("%d %d %d %d %d %d %d\n",
           __builtin_isnanf(f), __builtin_isnanl(nan),
           __builtin_isinff(d), __builtin_isinfl(d),
           __builtin_finite(nan), __builtin_finitef(f), __builtin_finitel(l));
    int evaluations = 0;
    int normal = __builtin_fpclassify(0, 1, 2, 3, 4, (++evaluations, d));
    printf("%d %d\n", normal, evaluations);
    return 0;
}
