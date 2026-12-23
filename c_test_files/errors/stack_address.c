// error: requires an address
void f(void) { __builtin_prefetch(); }
// ---
// error: must be an integer constant
void f(int *p, int n) { __builtin_prefetch(p, n); }
// ---
// error: must be an integer constant
void *f(int n) { return __builtin_frame_address(n); }
// ---
// error: must be an integer constant
void *f(int n) { return __builtin_return_address(n); }
// ---
// error: takes 1 argument(s)
void *f(void) { return __builtin_extract_return_addr(); }
