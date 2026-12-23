// error: symver attribute argument must have format
int api(void) __attribute__((symver("missing_version")));
// ---
// error: `symver` attribute requires a string literal
int api(void) __attribute__((symver(3)));
