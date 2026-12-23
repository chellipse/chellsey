// error: must be a pointer
void f(void) { __builtin_clear_padding(1); }
// ---
// error: points to incomplete type
struct S;
void f(struct S *p) { __builtin_clear_padding(p); }
// ---
// error: const-qualified
void f(const int *p) { __builtin_clear_padding(p); }
// ---
// error: atomic type
void f(_Atomic int *p) { __builtin_clear_padding(p); }
