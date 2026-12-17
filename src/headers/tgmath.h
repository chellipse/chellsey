/* <tgmath.h>: type-generic macros (N3220 7.22) over <math.h>'s real
   floating-point functions, selected with _Generic (the controlling
   expression is unevaluated, so each argument is still evaluated only
   once, in the chosen call). The selection follows the usual rules:
   long double if any argument is long double, else the double
   function if any is double (or none is floating), else the float
   function. Macros whose families also have complex counterparts are
   defined for real arguments only; the purely complex names map to
   the <complex.h> functions, which chellsey cannot form arguments of
   yet (__STDC_NO_COMPLEX__). */
#ifndef _CHELLSEY_TGMATH_H
#define _CHELLSEY_TGMATH_H

#include <math.h>

/* <math.h> macro-defines signbit too; redefine it to select by type. */
#undef signbit
#define signbit(x)                                                             \
    _Generic((x), float : __builtin_signbitf(x),                               \
             long double : __builtin_signbitl(x), default : __builtin_signbit(x))

/* One real argument (lrint & friends return integers, not floats). */
#define acos(x)   _Generic((x), float : acosf(x), long double : acosl(x), default : acos(x))
#define asin(x)   _Generic((x), float : asinf(x), long double : asinl(x), default : asin(x))
#define atan(x)   _Generic((x), float : atanf(x), long double : atanl(x), default : atan(x))
#define cos(x)    _Generic((x), float : cosf(x), long double : cosl(x), default : cos(x))
#define sin(x)    _Generic((x), float : sinf(x), long double : sinl(x), default : sin(x))
#define tan(x)    _Generic((x), float : tanf(x), long double : tanl(x), default : tan(x))
#define acosh(x)  _Generic((x), float : acoshf(x), long double : acoshl(x), default : acosh(x))
#define asinh(x)  _Generic((x), float : asinhf(x), long double : asinhl(x), default : asinh(x))
#define atanh(x)  _Generic((x), float : atanhf(x), long double : atanhl(x), default : atanh(x))
#define cosh(x)   _Generic((x), float : coshf(x), long double : coshl(x), default : cosh(x))
#define sinh(x)   _Generic((x), float : sinhf(x), long double : sinhl(x), default : sinh(x))
#define tanh(x)   _Generic((x), float : tanhf(x), long double : tanhl(x), default : tanh(x))
#define exp(x)    _Generic((x), float : expf(x), long double : expl(x), default : exp(x))
#define exp2(x)   _Generic((x), float : exp2f(x), long double : exp2l(x), default : exp2(x))
#define expm1(x)  _Generic((x), float : expm1f(x), long double : expm1l(x), default : expm1(x))
#define log(x)    _Generic((x), float : logf(x), long double : logl(x), default : log(x))
#define log10(x)  _Generic((x), float : log10f(x), long double : log10l(x), default : log10(x))
#define log1p(x)  _Generic((x), float : log1pf(x), long double : log1pl(x), default : log1p(x))
#define log2(x)   _Generic((x), float : log2f(x), long double : log2l(x), default : log2(x))
#define sqrt(x)   _Generic((x), float : sqrtf(x), long double : sqrtl(x), default : sqrt(x))
#define cbrt(x)   _Generic((x), float : cbrtf(x), long double : cbrtl(x), default : cbrt(x))
#define ceil(x)   _Generic((x), float : ceilf(x), long double : ceill(x), default : ceil(x))
#define floor(x)  _Generic((x), float : floorf(x), long double : floorl(x), default : floor(x))
#define trunc(x)  _Generic((x), float : truncf(x), long double : truncl(x), default : trunc(x))
#define round(x)  _Generic((x), float : roundf(x), long double : roundl(x), default : round(x))
#define nearbyint(x) \
    _Generic((x), float : nearbyintf(x), long double : nearbyintl(x), default : nearbyint(x))
#define rint(x)   _Generic((x), float : rintf(x), long double : rintl(x), default : rint(x))
#define fabs(x)   _Generic((x), float : fabsf(x), long double : fabsl(x), default : fabs(x))
#define logb(x)   _Generic((x), float : logbf(x), long double : logbl(x), default : logb(x))
#define ilogb(x)  _Generic((x), float : ilogbf(x), long double : ilogbl(x), default : ilogb(x))
#define lrint(x)  _Generic((x), float : lrintf(x), long double : lrintl(x), default : lrint(x))
#define llrint(x) _Generic((x), float : llrintf(x), long double : llrintl(x), default : llrint(x))
#define lround(x) _Generic((x), float : lroundf(x), long double : lroundl(x), default : lround(x))
#define llround(x) \
    _Generic((x), float : llroundf(x), long double : llroundl(x), default : llround(x))
#define erf(x)    _Generic((x), float : erff(x), long double : erfl(x), default : erf(x))
#define erfc(x)   _Generic((x), float : erfcf(x), long double : erfcl(x), default : erfc(x))
#define tgamma(x) _Generic((x), float : tgammaf(x), long double : tgammal(x), default : tgamma(x))
#define lgamma(x) _Generic((x), float : lgammaf(x), long double : lgammal(x), default : lgamma(x))

/* Two arguments, selected on their common type (C17 7.25p3: any integer
   argument promotes the selection to at least double, so float + int
   selects the double form rather than the float form). */
#define __tg_real(x) _Generic((x), float : 0.0f, long double : 0.0L, default : 0.0)
#define atan2(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : atan2f(x, y), long double : atan2l(x, y), \
             default : atan2(x, y))
#define pow(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : powf(x, y), long double : powl(x, y), \
             default : pow(x, y))
#define hypot(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : hypotf(x, y), long double : hypotl(x, y), \
             default : hypot(x, y))
#define fdim(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : fdimf(x, y), long double : fdiml(x, y), \
             default : fdim(x, y))
#define fmax(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : fmaxf(x, y), long double : fmaxl(x, y), \
             default : fmax(x, y))
#define fmin(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : fminf(x, y), long double : fminl(x, y), \
             default : fmin(x, y))
#define fmod(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : fmodf(x, y), long double : fmodl(x, y), \
             default : fmod(x, y))
#define remainder(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : remainderf(x, y), \
             long double : remainderl(x, y), default : remainder(x, y))
#define copysign(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : copysignf(x, y), \
             long double : copysignl(x, y), default : copysign(x, y))
#define nextafter(x, y) \
    _Generic(__tg_real(x) + __tg_real(y), float : nextafterf(x, y), \
             long double : nextafterl(x, y), default : nextafter(x, y))
#define remquo(x, y, p) \
    _Generic(__tg_real(x) + __tg_real(y), float : remquof(x, y, p), \
             long double : remquol(x, y, p), default : remquo(x, y, p))

/* Two arguments, selected on the first (the second is an integer
   exponent, an exponent or quotient pointer, or a long double that
   the long double form requires). */
#define frexp(x, p) \
    _Generic((x), float : frexpf(x, p), long double : frexpl(x, p), default : frexp(x, p))
/* the casts keep the unchosen associations type-correct (a checker
   may look at them) while being no-ops for the chosen one */
#define modf(x, p) \
    _Generic((x), float : modff(x, (float *)(p)), long double : modfl(x, (long double *)(p)), \
             default : modf(x, (double *)(p)))
#define ldexp(x, e) \
    _Generic((x), float : ldexpf(x, e), long double : ldexpl(x, e), default : ldexp(x, e))
#define scalbn(x, e) \
    _Generic((x), float : scalbnf(x, e), long double : scalbnl(x, e), default : scalbn(x, e))
#define scalbln(x, e) \
    _Generic((x), float : scalblnf(x, e), long double : scalblnl(x, e), default : scalbln(x, e))
#define nexttoward(x, y) \
    _Generic((x), float : nexttowardf(x, y), long double : nexttowardl(x, y), \
             default : nexttoward(x, y))

/* Three arguments, selected on their common type. */
#define fma(x, y, z) \
    _Generic(__tg_real(x) + __tg_real(y) + __tg_real(z), float : fmaf(x, y, z), \
             long double : fmal(x, y, z), default : fma(x, y, z))

/* Purely complex families: the macro names exist, but complex
   arguments cannot be formed while _Complex is unsupported. */
#define cacos(z)  cacos(z)
#define casin(z)  casin(z)
#define catan(z)  catan(z)
#define ccos(z)   ccos(z)
#define csin(z)   csin(z)
#define ctan(z)   ctan(z)
#define cacosh(z) cacosh(z)
#define casinh(z) casinh(z)
#define catanh(z) catanh(z)
#define ccosh(z)  ccosh(z)
#define csinh(z)  csinh(z)
#define ctanh(z)  ctanh(z)
#define cexp(z)   cexp(z)
#define clog(z)   clog(z)
#define cpow(x, y) cpow(x, y)
#define csqrt(z)  csqrt(z)
#define cabs(z)   cabs(z)
#define carg(z)   carg(z)
#define cimag(z)  cimag(z)
#define creal(z)  creal(z)
#define conj(z)   conj(z)
#define cproj(z)  cproj(z)

#endif /* _CHELLSEY_TGMATH_H */
