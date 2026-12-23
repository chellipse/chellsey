// error: invalid use of void expression
int f(void) { return __builtin_classify_type((void)0); }
// ---
// error: invalid use of void expression
int f(void) { return __builtin_classify_type(1, (void)0); }
