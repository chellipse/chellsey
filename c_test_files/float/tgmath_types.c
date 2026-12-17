// std: c17
// Exhaustive result-type check for every real type-generic macro in C17 7.25
// using unevaluated _Generic + sizeof (so no libm call is linked).
#include <stdio.h>
#include <tgmath.h>

#define KIND(e) _Generic((e), \
    float : 1, \
    double : 2, \
    long double : 3, \
    int : 4, \
    long : 5, \
    long long : 6, \
    default : 0)

#define CHECK1(fn) \
    (KIND(fn(f)) == 1 && KIND(fn(d)) == 2 && KIND(fn(l)) == 3 && KIND(fn(i)) == 2)

#define CHECK2(fn) \
    (KIND(fn(f, f)) == 1 && KIND(fn(f, i)) == 2 && KIND(fn(i, f)) == 2 && \
     KIND(fn(i, i)) == 2 && KIND(fn(f, d)) == 2 && KIND(fn(f, l)) == 3 && \
     KIND(fn(i, l)) == 3 && KIND(fn(d, l)) == 3)

#define CHECK1_INT(fn, k) \
    (KIND(fn(f)) == (k) && KIND(fn(d)) == (k) && KIND(fn(l)) == (k) && KIND(fn(i)) == (k))

#define CHECK1_EXTRA(fn, extra) \
    (KIND(fn(f, extra)) == 1 && KIND(fn(d, extra)) == 2 && \
     KIND(fn(l, extra)) == 3 && KIND(fn(i, extra)) == 2)

int main(void) {
    float f = 1.0f;
    double d = 1.0;
    long double l = 1.0L;
    int i = 1;
    int ex = 0;

    int ok = 1;
    /* C17 7.25p4 (real arms of real/complex families) */
    ok &= CHECK1(acos) && CHECK1(asin) && CHECK1(atan);
    ok &= CHECK1(acosh) && CHECK1(asinh) && CHECK1(atanh);
    ok &= CHECK1(cos) && CHECK1(sin) && CHECK1(tan);
    ok &= CHECK1(cosh) && CHECK1(sinh) && CHECK1(tanh);
    ok &= CHECK1(exp) && CHECK1(log) && CHECK1(sqrt) && CHECK1(fabs);
    ok &= CHECK2(pow);

    /* C17 7.25p5 (real-only 1-arg float-returning families) */
    ok &= CHECK1(cbrt) && CHECK1(ceil) && CHECK1(erf) && CHECK1(erfc);
    ok &= CHECK1(exp2) && CHECK1(expm1) && CHECK1(floor) && CHECK1(lgamma);
    ok &= CHECK1(log10) && CHECK1(log1p) && CHECK1(log2) && CHECK1(logb);
    ok &= CHECK1(nearbyint) && CHECK1(rint) && CHECK1(round) && CHECK1(tgamma) && CHECK1(trunc);

    /* C17 7.25p5 (integer-returning families) */
    ok &= CHECK1_INT(ilogb, 4);
    ok &= CHECK1_INT(lrint, 5) && CHECK1_INT(lround, 5);
    ok &= CHECK1_INT(llrint, 6) && CHECK1_INT(llround, 6);

    /* C17 7.25p5 (2-arg generic families) */
    ok &= CHECK2(atan2) && CHECK2(copysign) && CHECK2(fdim) && CHECK2(fmax);
    ok &= CHECK2(fmin) && CHECK2(fmod) && CHECK2(hypot) && CHECK2(nextafter) && CHECK2(remainder);
    ok &= (KIND(remquo(f, f, &ex)) == 1 && KIND(remquo(f, i, &ex)) == 2 &&
           KIND(remquo(i, f, &ex)) == 2 && KIND(remquo(f, l, &ex)) == 3);

    /* C17 7.25p5 (1st-arg generic families) */
    ok &= CHECK1_EXTRA(frexp, &ex);
    ok &= CHECK1_EXTRA(ldexp, 2) && CHECK1_EXTRA(scalbn, 2) && CHECK1_EXTRA(scalbln, 2L);
    ok &= CHECK1_EXTRA(nexttoward, 2.0L);

    /* C17 7.25p5 (3-arg generic fma) */
    ok &= (KIND(fma(f, f, f)) == 1 && KIND(fma(f, f, i)) == 2 &&
           KIND(fma(i, f, f)) == 2 && KIND(fma(f, d, f)) == 2 &&
           KIND(fma(f, i, l)) == 3 && KIND(fma(d, d, l)) == 3);

    /* Spot-check sizes too */
    printf("ok=%d pow=%zu,%zu fmod=%zu nexttoward=%zu fma=%zu,%zu\n",
           ok,
           sizeof(pow(f, i)), sizeof(pow(f, f)),
           sizeof(fmod(f, f)),
           sizeof(nexttoward(f, l)),
           sizeof(fma(f, f, i)), sizeof(fma(f, f, f)));
    return ok ? 0 : 1;
}
