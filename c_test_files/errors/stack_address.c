// error: requires an address
void f(void) { __builtin_prefetch(); }
// ---
// error: takes 1 argument(s)
void *f(void) { return __builtin_extract_return_addr(); }
