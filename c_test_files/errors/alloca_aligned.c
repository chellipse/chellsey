// error: must be a constant integer power of 2 between 8 and 2147483648 bits
void f(int n) { __builtin_alloca_with_align(16, n); }
// ---
// error: must be a constant integer power of 2
void f(void) { __builtin_alloca_with_align(16, 24); }
// ---
// error: must be a constant integer power of 2
void f(void) { __builtin_alloca_with_align(16, 4); }
// ---
// error: must be a constant integer power of 2
void f(void) { __builtin_alloca_with_align_and_max(16, 1ULL << 32, 64); }
// ---
// error: must be a constant integer
void f(int n) { __builtin_alloca_with_align_and_max(16, 64, n); }
