// error: unreachable fallback
// std: gnu17
int bad(void) __attribute__((error("unreachable fallback")));
int f(void) { return 0 ?: bad(); }
