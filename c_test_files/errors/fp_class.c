// error: non-floating-point argument
int f(void) { return __builtin_isfinite(1); }
// ---
// error: non-floating-point argument
int f(void) { return __builtin_fpclassify(0, 1, 2, 3, 4, 1); }
// ---
// error: non-const integer argument 3
int f(int code) { return __builtin_fpclassify(0, 1, code, 3, 4, 1.0); }
