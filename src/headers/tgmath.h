/* <tgmath.h>: type-generic macros (C17 7.25) over the functions of
   <math.h> and <complex.h>, selected with _Generic (the controlling
   expression is unevaluated, so each argument is still evaluated only
   once, in the chosen call). The selection follows the usual rules:
   long double if any argument is long double, else the double
   function if any is double (or none is floating), else the float
   function; and if any argument is complex, the complex function of
   that precision, for the families that have one. */
#ifndef _CHELLSEY_TGMATH_H
#define _CHELLSEY_TGMATH_H

#if defined(__STDC_VERSION__) && __STDC_VERSION__ >= 202311L
#ifndef __STDC_VERSION_TGMATH_H__
#define __STDC_VERSION_TGMATH_H__ 202311L
#endif
#endif

#include <math.h>
#include <complex.h>

/* A zero of the type the usual arithmetic conversions give the
   arguments, an integer argument counting as double (7.25p3). */
#define __tg_type(x)                                                           \
    _Generic((x), float : 0.0f, long double : 0.0L,                            \
             float _Complex : (float _Complex)0,                               \
             double _Complex : (double _Complex)0,                             \
             long double _Complex : (long double _Complex)0, default : 0.0)

/* The function of family `fn` (complex counterpart `cfn`) for type `t`;
   the call follows the selection, so its arguments convert to the chosen
   function's parameters. */
#define __tg_select(t, fn, cfn)                                                \
    _Generic((t), float : fn##f, long double : fn##l, float _Complex : cfn##f, \
             double _Complex : cfn, long double _Complex : cfn##l, default : fn)

/* <math.h> macro-defines signbit too; redefine it to select by type. */
#undef signbit
#define signbit(x)                                                             \
    _Generic((x), float : __builtin_signbitf(x),                               \
             long double : __builtin_signbitl(x), default : __builtin_signbit(x))

/* The families with complex counterparts (7.25p4); `fabs` of a complex
   argument is `cabs`. */
#define acos(x)   __tg_select(__tg_type(x), acos, cacos)(x)
#define asin(x)   __tg_select(__tg_type(x), asin, casin)(x)
#define atan(x)   __tg_select(__tg_type(x), atan, catan)(x)
#define cos(x)    __tg_select(__tg_type(x), cos, ccos)(x)
#define sin(x)    __tg_select(__tg_type(x), sin, csin)(x)
#define tan(x)    __tg_select(__tg_type(x), tan, ctan)(x)
#define acosh(x)  __tg_select(__tg_type(x), acosh, cacosh)(x)
#define asinh(x)  __tg_select(__tg_type(x), asinh, casinh)(x)
#define atanh(x)  __tg_select(__tg_type(x), atanh, catanh)(x)
#define cosh(x)   __tg_select(__tg_type(x), cosh, ccosh)(x)
#define sinh(x)   __tg_select(__tg_type(x), sinh, csinh)(x)
#define tanh(x)   __tg_select(__tg_type(x), tanh, ctanh)(x)
#define exp(x)    __tg_select(__tg_type(x), exp, cexp)(x)
#define log(x)    __tg_select(__tg_type(x), log, clog)(x)
#define sqrt(x)   __tg_select(__tg_type(x), sqrt, csqrt)(x)
#define fabs(x)   __tg_select(__tg_type(x), fabs, cabs)(x)
#define pow(x, y) __tg_select(__tg_type(x) + __tg_type(y), pow, cpow)(x, y)

/* The real-only families: one real argument (lrint & friends return
   integers, not floats). */
#define exp2(x)   _Generic((x), float : exp2f(x), long double : exp2l(x), default : exp2(x))
#define expm1(x)  _Generic((x), float : expm1f(x), long double : expm1l(x), default : expm1(x))
#define log10(x)  _Generic((x), float : log10f(x), long double : log10l(x), default : log10(x))
#define log1p(x)  _Generic((x), float : log1pf(x), long double : log1pl(x), default : log1p(x))
#define log2(x)   _Generic((x), float : log2f(x), long double : log2l(x), default : log2(x))
#define cbrt(x)   _Generic((x), float : cbrtf(x), long double : cbrtl(x), default : cbrt(x))
#define ceil(x)   _Generic((x), float : ceilf(x), long double : ceill(x), default : ceil(x))
#define floor(x)  _Generic((x), float : floorf(x), long double : floorl(x), default : floor(x))
#define trunc(x)  _Generic((x), float : truncf(x), long double : truncl(x), default : trunc(x))
#define round(x)  _Generic((x), float : roundf(x), long double : roundl(x), default : round(x))
#define nearbyint(x) \
    _Generic((x), float : nearbyintf(x), long double : nearbyintl(x), default : nearbyint(x))
#define rint(x)   _Generic((x), float : rintf(x), long double : rintl(x), default : rint(x))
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

/* The complex-only functions without a real counterpart take any real or
   complex argument (7.25p5): a real one selects the complex function of
   its own precision. */
#define __tg_complex(t, cfn)                                                   \
    _Generic((t), float : cfn##f, float _Complex : cfn##f, long double : cfn##l, \
             long double _Complex : cfn##l, default : cfn)
#define carg(z)   __tg_complex(__tg_type(z), carg)(z)
#define cimag(z)  __tg_complex(__tg_type(z), cimag)(z)
#define conj(z)   __tg_complex(__tg_type(z), conj)(z)
#define cproj(z)  __tg_complex(__tg_type(z), cproj)(z)
#define creal(z)  __tg_complex(__tg_type(z), creal)(z)

#endif /* _CHELLSEY_TGMATH_H */
