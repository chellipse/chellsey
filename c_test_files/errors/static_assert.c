// error: static assertion failed: "nope"
int main(void) { _Static_assert(0, "nope"); return 0; }
// ---
// error: static assertion failed
int main(void) { _Static_assert(0); return 0; }
// ---
// error: static assertion failed: "math"
static_assert(2 == 3, "math");
int main(void) { return 0; }
// ---
// error: static assertion failed: "ab"
int main(void) { _Static_assert(0, "a" "b"); return 0; }
// ---
// error: static assertion failed
static_assert(sizeof(int) == 8);
int main(void) { return 0; }
// ---
// error: expression in static assertion is not an integer constant expression
int main(void) { int x = 1; _Static_assert(x); return 0; }
// ---
// error: expression in static assertion has non-integer type `void *`
int main(void) { _Static_assert((void *)0); return 0; }
// ---
// error: expression in static assertion has non-integer type `nullptr_t`
int main(void) { _Static_assert(nullptr); return 0; }
// ---
// error: expected a string literal
int main(void) { _Static_assert(0, 65); return 0; }
