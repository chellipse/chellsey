// error: `signed _BitInt` argument must be at least 2
// std: c23
_BitInt(1) x;
int main(void) { return 0; }
// ---
// error: `signed _BitInt` argument must be at least 2
// std: c23
signed _BitInt(1) x;
int main(void) { return 0; }
// ---
// error: `_BitInt` argument `0` is not a positive integer constant expression
// std: c23
unsigned _BitInt(0) x;
int main(void) { return 0; }
// ---
// error: `_BitInt` argument `-1` is not a positive integer constant expression
// std: c23
_BitInt(-1) x;
int main(void) { return 0; }
// ---
// error: `_BitInt` argument `65536` is larger than `BITINT_MAXWIDTH`
// std: c23
unsigned _BitInt(65536) x;
int main(void) { return 0; }
// ---
// error: `_BitInt` argument is not an integer constant expression
// std: c23
int main(void) { int n = 8; _BitInt(n) x = 0; return (int)x; }
// ---
// error: `_BitInt` argument is not an integer constant expression
// std: c23
_BitInt(8.0) x;
int main(void) { return 0; }
// ---
// error: both `long` and `_BitInt` in one specifier run
// std: c23
long _BitInt(8) x;
int main(void) { return 0; }
// ---
// error: both `short` and `_BitInt` in one specifier run
// std: c23
_BitInt(8) short x;
int main(void) { return 0; }
// ---
// error: both `_Complex` and `_BitInt` in one specifier run
// std: c23
_Complex _BitInt(8) x;
int main(void) { return 0; }
// ---
// error: two base types in one specifier run
// std: c23
_BitInt(8) int x;
int main(void) { return 0; }
// ---
// error: two base types in one specifier run
// std: c23
char _BitInt(8) x;
int main(void) { return 0; }
// ---
// error: two base types in one specifier run
// std: c23
_BitInt(8) _BitInt(8) x;
int main(void) { return 0; }
// ---
// error: expected
// std: c23
_BitInt x;
int main(void) { return 0; }
// ---
// error: invalid `enum` underlying type
// std: c23
enum E : _BitInt(8) { A };
int main(void) { return A; }
// ---
// error: invalid `enum` underlying type
// std: c23
enum E : unsigned _BitInt(32) { A };
int main(void) { return A; }
// ---
// error: invalid integer constant suffix `wbi`
// std: gnu23
int main(void) { return (int)__real__ 1wbi; }
// ---
// tbd: `_BitInt(129)` wider than 128 bits is not yet supported (TBD)
// std: c23
_BitInt(129) x;
int main(void) { return 0; }
// ---
// tbd: `_BitInt(256)` wider than 128 bits is not yet supported (TBD)
// std: c23
unsigned _BitInt(256) x;
int main(void) { return 0; }
// ---
// tbd: `wb` constant wider than 128 bits is not yet supported (TBD)
// std: c23
int main(void) { return 0x100000000000000000000000000000000uwb == 0; }
// ---
// tbd: `wb` constant wider than 128 bits is not yet supported (TBD)
// std: c23
int main(void) { return 0x80000000000000000000000000000000wb == 0; }
// ---
// error: width of `b` exceeds its type
// std: c23
struct S { _BitInt(8) b : 9; };
int main(void) { return 0; }
// ---
// error: width of `b` exceeds its type
// std: c23
struct S { unsigned _BitInt(100) b : 101; };
int main(void) { return 0; }
// ---
// error: `__auto_type` used with a bit-field initializer
// std: gnu23
struct S { unsigned _BitInt(40) b : 35; } s;
int main(void) { __auto_type x = s.b; return (int)x; }
