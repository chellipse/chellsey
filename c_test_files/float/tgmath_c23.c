// flags: -std=c23
// The system <tgmath.h> over `__builtin_tgmath` (N3220 7.27): the C23
// families (the pi functions, exp2m1, compoundn, fmaximum, roundeven,
// nextup, fromfp, ...), the narrowing macros (fadd, dadd, f32add,
// f64xadd), and _FloatN/_FloatNx dispatch with the IEC 60559 types
// extension, real and complex, nested calls evaluating each argument once.
#define __STDC_WANT_IEC_60559_TYPES_EXT__ 1
#define __STDC_WANT_IEC_60559_FUNCS_EXT__ 1
#include <stdio.h>
#include <tgmath.h>

#define T(e)                                                                   \
  _Generic((e), float: "float", double: "double", long double: "long double",  \
      _Float32: "_Float32", _Float64: "_Float64", _Float128: "_Float128",      \
      _Float32x: "_Float32x", _Float64x: "_Float64x", float _Complex: "cfloat", \
      double _Complex: "cdouble", long double _Complex: "cldouble",            \
      _Complex _Float32: "c_Float32", _Complex _Float64: "c_Float64",          \
      _Complex _Float128: "c_Float128", int: "int", long: "long",              \
      default: "other")
#define P(e) printf("%-24s %-12s %.6Lg\n", #e, T(e), (long double)(e))
#define PC(e)                                                                  \
  printf("%-24s %-12s %.6Lg %.6Lg\n", #e, T(e), (long double)__real__(e),    \
         (long double)__imag__(e))

static int calls;
static float next(void) {
  calls++;
  return 0.5f;
}

int main(void) {
  float f = 0.5f;
  double d = 0.25;
  long double l = 0.125L;
  int i = 2;
  _Float32 f32 = 0.5f32;
  _Float64 f64 = 0.75f64;
  _Float128 f128 = 0.375f128;
  _Float32x f32x = 0.5f32x;
  _Float64x f64x = 0.5f64x;
  _Complex double zd = 1.0 + 2.0 * I;
  _Complex float zf = 1.0f + 1.0f * I;
  _Complex _Float128 zq = 1.0f128 + 0.5f128 * I;
  printf("VER=%ld\n", (long)__STDC_VERSION_TGMATH_H__);
  P(sinpi(f)); P(sinpi(d)); P(cospi(l)); P(tanpi(i));
  P(sin(f32)); P(cos(f64)); P(exp(f128)); P(sqrt(f32x)); P(sqrt(f64x));
  P(atan2pi(f, d)); P(exp2m1(f)); P(exp10m1(d)); P(log2p1(f128)); P(rsqrt(f));
  P(compoundn(d, 3)); P(pown(f, 2)); P(powr(d, d)); P(rootn(f128, 2));
  P(fmaximum(f, i)); P(fminimum_num(f32, f64)); P(fmaximum_mag(l, d));
  P(roundeven(f)); P(nextup(f)); P(nextdown(d)); P(fromfp(d, 0, 32));
  P(llogb(f)); P(ilogb(f128)); P(acospi(f)); P(asinpi(d));
  P(fadd(d, d)); P(fadd(f, i)); P(dadd(l, l)); P(fmul(l, f));
  P(f32add(f64, f64)); P(f32sqrt(d)); P(f64div(f128, f128));
  P(f32xfma(d, d, d)); P(f64xadd(f128, i));
  P(pow(f, i)); P(pow(f32, f32)); P(hypot(i, i)); P(fma(f, f, f));
  P(ldexp(f32, 3)); P(fabs(f32)); P(fmax(f, i)); P(fmin(l, d));
  P(fmaximum_num(f32x, i)); P(fminimum(f64x, d));
  P(fabs(zd)); P(carg(zd)); P(creal(f)); P(cimag(zf)); P(fabs(zq));
  PC(sin(zd)); PC(pow(zf, f)); PC(conj(d)); PC(cproj(zf)); PC(exp(zf));
  PC(sqrt(zq)); PC(cos(zq));
  P(cbrt(sin(cos(tan(next())))));
  printf("calls=%d\n", calls);
  return 0;
}
