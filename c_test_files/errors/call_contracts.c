// error: `returns_nonnull` attribute on a function not returning a pointer
int f(void) __attribute__((returns_nonnull));
// ---
// error: wrong number of arguments specified for `const` attribute
int f(void) __attribute__((const(1)));
// ---
// error: wrong number of arguments specified for `pure` attribute
int f(void) __attribute__((pure(1)));
