// error: invalid type specifier combination
int main(void) { long __int128 x = 0; return x != 0; }
// ---
// error: invalid type specifier combination
int main(void) { short __int128 x = 0; return x != 0; }
// ---
// error: two base types in one specifier run
int main(void) { __int128 double x = 0; return x != 0; }
// ---
// error: two base types in one specifier run
int main(void) { __int128 float x = 0; return x != 0; }
// ---
// error: two base types in one specifier run
int main(void) { __int128 int x = 0; return x != 0; }
// ---
// error: both `signed` and `unsigned` in one specifier run
int main(void) { signed unsigned __int128 x = 0; return x != 0; }
// ---
// error: width of `a` exceeds its type
struct S { __int128 a : 129; };
int main(void) { return 0; }
// ---
// error: negative width in bit-field `a`
struct S { unsigned __int128 a : -1; };
int main(void) { return 0; }
// ---
// error: zero width for bit-field `a`
struct S { __int128 a : 0; };
int main(void) { return 0; }
// ---
// error: bit-field `a` has atomic type
struct S { _Atomic __int128 a : 64; };
int main(void) { return 0; }
