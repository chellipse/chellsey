// error: no matching function for type-generic call
static int gf(float x) { return x != 0; }
static int gd(double x) { return x != 0; }
static int gl(long double x) { return x != 0; }
int main(void) {
  _Float32 v = 1;
  return __builtin_tgmath(gf, gd, gl, v);
}
// ---
// error: no matching function for type-generic call
static float nd(double x) { return x; }
static float nl(long double x) { return x; }
int main(void) {
  _Complex double z = 1;
  return __builtin_tgmath(nd, nl, z) != 0;
}
// ---
// error: argument 2 of `__builtin_tgmath` has wrong number of arguments
static float f1(float x) { return x; }
static double f2(double x, double y) { return x + y; }
int main(void) { return __builtin_tgmath(f1, f2, 1.0, 2.0) != 0; }
// ---
// error: too few arguments to `__builtin_tgmath`
static float f1(float x) { return x; }
int main(void) { return __builtin_tgmath(f1, 1.0f) != 0; }
// ---
// error: argument 2 of `__builtin_tgmath` is not a prototyped, non-variadic function
static float f1(float x) { return x; }
static double f2(double x, ...) { return x; }
int main(void) { return __builtin_tgmath(f1, f2, 1.0) != 0; }
// ---
// error: invalid type of argument 1 of type-generic function
static float f1(float x) { return x; }
static double f2(double x) { return x; }
int main(void) { int *p = 0; return __builtin_tgmath(f1, f2, p) != 0; }
