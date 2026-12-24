// error: old-style function definition
// std: c23
// flags: -pedantic-errors
int f(a, b) int a; int b; { return a + b; }
int main(void) { return f(1, 2) - 3; }
// ---
// error: old-style function definition
// std: gnu23
// flags: -pedantic-errors
int f(a) int a; { return a; }
int main(void) { return f(0); }
// ---
// error: zero or negative size array `a`
// std: c23
// flags: -pedantic-errors
int a[] = {};
int main(void) { return sizeof a; }
// ---
// error: zero or negative size array `a`
// std: gnu23
// flags: -pedantic
int main(void) { int a[] = {}; return sizeof a; }
// ---
// error: zero or negative size array `a`
// std: c23
// flags: -pedantic
static int a[] = {};
int main(void) { return sizeof a; }
// ---
// error: pointer targets differ in signedness
// std: c23
// flags: -pedantic-errors
const char *p = u8"hello";
int main(void) { return p[0] != 'h'; }
// ---
// error: ISO C does not allow `_Alignof (expression)`
// std: c23
// flags: -pedantic-errors
int f(void) { int x = 1; return alignof(x); }
int main(void) { return f() != 4; }
// ---
// error: ISO C does not support use of type name as `_Generic` controlling operand before C2Y
// std: c23
// flags: -pedantic-errors
int x = _Generic(int, int: 1, default: 0);
int main(void) { return x != 1; }
// ---
// error: ISO C does not support use of type name as `_Generic` controlling operand before C2Y
// std: gnu17
// flags: -pedantic-errors
int x = _Generic(const int, int: 1, default: 0);
int main(void) { return x; }
// ---
// error: `nodiscard` attribute can only be applied to functions
// std: c23
// flags: -pedantic-errors
[[nodiscard]] int x;
int main(void) { return x; }
// ---
// error: standard `noreturn` attribute can only be applied to functions
// std: gnu23
// flags: -pedantic-errors
[[noreturn]] int x;
int main(void) { return x; }
