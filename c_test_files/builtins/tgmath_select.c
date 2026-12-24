// `__builtin_tgmath` selection (gcc): the function whose generic
// parameter type is the arguments' common type (integers as double, or
// _Float32x beside a _FloatNx argument; complex if any argument is, or
// if every function is); for a family with one floating return type
// (narrowing), else the first function whose type holds that type.
#include <stdio.h>

static const char *last;
#define D(n, t) static t n(t x, t y) { (void)y; last = #n; return x; }
#define N(n, t, r) static r n(t x, t y) { (void)x; (void)y; last = #n; return 0; }
#define C(n, t) static t n(t x) { last = #n; return x; }
#define R(n, t, r) static r n(t x) { (void)x; last = #n; return 0; }
D(gf, float) D(gd, double) D(gl, long double) D(g32, _Float32) D(g64, _Float64)
D(g128, _Float128) D(g32x, _Float32x) D(g64x, _Float64x)
N(nd, double, float) N(nl, long double, float)
N(n64, _Float64, float) N(n128, _Float128, float) N(n32x, _Float32x, float)
N(n64x, _Float64x, float)
N(x64x, _Float64x, _Float32x) N(x128, _Float128, _Float32x) N(x64, _Float64, _Float32x)
C(cf, float) C(cd, double) C(cl, long double)
C(ccf, _Complex float) C(ccd, _Complex double) C(ccl, _Complex long double)
R(rcf, _Complex float, float) R(rcd, _Complex double, double)
R(rcl, _Complex long double, long double)
R(af, float, float) R(ad, double, float) R(al, long double, float)

#define G(a, b) __builtin_tgmath(gf, gd, gl, g32, g64, g128, g32x, g64x, a, b)
#define S(a, b) __builtin_tgmath(gf, gd, gl, a, b)
#define NF(a, b) __builtin_tgmath(nd, nl, a, b)
#define N32(a, b) __builtin_tgmath(n64, n128, n32x, n64x, a, b)
#define N32X(a, b) __builtin_tgmath(n64x, n128, n64, a, b)
#define X(a, b) __builtin_tgmath(x64x, x128, x64, a, b)
#define CC(a) __builtin_tgmath(cf, cd, cl, ccf, ccd, ccl, a)
#define RC(a) __builtin_tgmath(rcf, rcd, rcl, a)
#define A(a) __builtin_tgmath(af, ad, al, a)
#define P(e) ((void)(e), printf("%-16s %s\n", #e, last))

static int evals;
static int one(void) {
  evals++;
  return 1;
}

int main(void) {
  float f = 1; double d = 1; long double l = 1; int i = 1; char c = 1;
  unsigned long long u = 1; _Bool b = 1; enum { EE } e = EE;
  _Float32 f32 = 1; _Float64 f64 = 1; _Float128 f128 = 1;
  _Float32x f32x = 1; _Float64x f64x = 1;
  _Complex float zf = 1; _Complex double zd = 1; _Complex long double zl = 1;
  _Complex int zi = 1;
  struct { int bits : 3; } bf = { 1 };
  P(G(f, f)); P(G(d, d)); P(G(l, l)); P(G(i, i)); P(G(c, u)); P(G(f, i));
  P(G(f, d)); P(G(f, l)); P(G(f32, f32)); P(G(f32, f)); P(G(f32, d));
  P(G(f32, i)); P(G(f64, i)); P(G(f64, d)); P(G(f64, f32)); P(G(f128, i));
  P(G(f128, l)); P(G(f32x, i)); P(G(f32x, f)); P(G(f32x, d)); P(G(f32x, f64));
  P(G(f64x, i)); P(G(f64x, l)); P(G(f64x, f128)); P(G(f32x, f32));
  P(G(f64x, d)); P(G(f32x, f64x)); P(G(b, e)); P(G(bf.bits, f));
  P(S(f, f)); P(S(i, f)); P(S(l, i));
  P(NF(f, f)); P(NF(d, f)); P(NF(i, i)); P(NF(l, f)); P(NF(f32, f32));
  P(NF(f64, f)); P(NF(f32x, f));
  P(N32(f, f)); P(N32(d, d)); P(N32(i, i)); P(N32(f32, f32)); P(N32(f64, f64));
  P(N32(f32x, f32x)); P(N32(l, l)); P(N32(f128, i)); P(N32(f64x, i));
  P(N32(f32x, i)); P(N32(f32x, f64)); P(N32(f32, i));
  P(N32X(f, f)); P(N32X(d, d)); P(N32X(i, i)); P(N32X(f32x, f32x));
  P(N32X(f64, f64)); P(N32X(f32x, i)); P(N32X(l, l)); P(N32X(f128, f));
  P(X(i, i)); P(X(d, d)); P(X(f, i)); P(X(f32x, i)); P(X(l, i)); P(X(f64, f64));
  P(CC(f)); P(CC(d)); P(CC(i)); P(CC(zf)); P(CC(zd)); P(CC(zl)); P(CC(zi));
  P(CC(c)); P(RC(f)); P(RC(zd)); P(RC(i)); P(RC(zi)); P(RC(zl));
  P(A(f32)); P(A(f)); P(A(d)); P(A(i));
  P(G(one(), S(one(), (double)one())));
  printf("evals=%d\n", evals);
  return 0;
}
