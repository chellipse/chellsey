// error: initializer
double a = __builtin_nan("invalid");
// ---
// error: incompatible
float f(void) { return __builtin_nansf(3); }
