// error: called object `x` is not a function or function pointer
int main(void) { int x = 0; return x(); }
// ---
// error: called object is not a function or function pointer (have `int`)
int main(void) { int *p = 0; return (*p)(); }
// ---
// error: called object is not a function or function pointer (have `nullptr_t`)
int main(void) { return nullptr(); }
// ---
// error: called object `pp` is not a function or function pointer
int f(void);
int main(void) { int (*p)(void) = f; int (**pp)(void) = &p; return pp(); }
// ---
// error: `fp` takes 1 argument(s), but 2 given
int main(void) { int (*fp)(int) = 0; return fp(1, 2); }
// ---
// error: the called function takes 2 argument(s), but 1 given
int f(int, int);
int main(void) { return (*f)(1); }
// ---
// error: incompatible types assigning `int *` to `int`
int main(void) { int (*fp)(int) = 0; int *p = 0; return fp(p); }
// ---
// error: void value not ignored as it ought to be
void g(void);
int main(void) { void (*p)(void) = g; return p(); }
// ---
// error: incompatible types assigning `int (*)(int)` to `long (*)(int)`
int g(int);
long (*pick(void))(int) { return g; }
int main(void) { return 0; }
