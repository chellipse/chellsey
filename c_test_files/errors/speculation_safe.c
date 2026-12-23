// error: must have pointer or integer type
int f(void) { return __builtin_speculation_safe_value(1.0); }
// ---
// error: must be compatible
int f(void) { return __builtin_speculation_safe_value(1U, 0); }
// ---
// error: must be compatible
int *f(int *p) { return __builtin_speculation_safe_value(p, 0); }
