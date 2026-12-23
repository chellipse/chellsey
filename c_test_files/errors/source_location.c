// error: takes 0 argument(s)
int f(void) { return __builtin_LINE(1); }
// ---
// error: takes 0 argument(s)
const char *f(void) { return __builtin_FILE(1); }
// ---
// error: takes 0 argument(s)
const char *f(void) { return __builtin_FUNCTION(1); }
