// error: use of undeclared identifier `true`
// std: c11
int main(void) { return true; }
// ---
// error: expected ';'
// std: c11
int main(void) { bool b = 1; return b; }
// ---
// error: use of undeclared identifier `nullptr`
// std: c17
int main(void) { int *p = nullptr; return p != 0; }
// ---
// error: call to undeclared function `static_assert`
// std: c11
int main(void) { static_assert(1); return 0; }
// ---
// error: expected an expression
// std: c11
int main(void) { return alignof(int); }
// ---
// error: expected ';'
// std: c11
int main(void) { typeof(1) x = 0; return x; }
// ---
// error: expected ';'
// std: gnu11
int main(void) { typeof_unqual(1) x = 0; return x; }
// ---
// error: digit separators require C23
// std: gnu11
int main(void) { return 1'000 - 1000; }
// ---
// error: expected ';'
// std: c11
int main(void) { return u8'a' - 97; }
// ---
// error: `#elifdef` is a C23 directive
// std: c17
#if 1
#elifdef A
#endif
int main(void) { return 0; }
// ---
// error: parameter names without types in a function declaration
// std: c11
int f(x);
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
// std: c11
int f(int);
int f() { return 0; }
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
// std: c11
int f();
int f(char c);
int main(void) { return 0; }
// ---
// error: `f` takes 0 argument(s), but 1 given
// std: c23
int f();
int main(void) { return f(1); }
int f() { return 0; }
// ---
// tbd: passing arguments to `f`, declared without a prototype, is not yet supported (TBD)
// std: c11
int f();
int main(void) { return f(1); }
int f(int x) { return x - 1; }
// ---
// tbd: passing arguments to `f`, declared without a prototype, is not yet supported (TBD)
// std: gnu17
int f() { return 0; }
int main(void) { return f(1); }
// ---
// tbd: redeclaring `f` between `()` and a parameter list is not yet supported (TBD)
// std: c11
int f();
int f(int x) { return x; }
int main(void) { return f(0); }
// ---
// tbd: old-style (K&R) function definitions are not yet supported (TBD)
// std: c11
int f(x) int x; { return x; }
int main(void) { return 0; }
// ---
// tbd: old-style (K&R) function definitions are not yet supported (TBD)
int f(x, y) int x; int y; { return x + y; }
int main(void) { return 0; }
// ---
// tbd: this type specifier is not yet supported (TBD)
// std: gnu11
int main(void) { typeof(1) x = 0; return x; }
// ---
// tbd: encoding-prefixed literals are TBD
// std: c23
int main(void) { return u8'a' - 97; }
