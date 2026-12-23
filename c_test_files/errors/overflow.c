// error: requires three arguments
int f(void) { return __builtin_add_overflow(1, 2); }
// ---
// error: must have integer type
int f(int *r) { return __builtin_sub_overflow(1.0, 2, r); }
// ---
// error: must point to a writable
int f(const int *r) { return __builtin_mul_overflow(1, 2, r); }
// ---
// error: must point to a writable
int f(_Bool *r) { return __builtin_add_overflow(1, 2, r); }
// ---
// error: must point to a writable
int f(_Atomic int *r) { return __builtin_add_overflow(1, 2, r); }
// ---
// error: must have non-boolean, non-enum integer type
enum E { member };
int f(enum E e) { return __builtin_mul_overflow_p(1, 2, e); }
