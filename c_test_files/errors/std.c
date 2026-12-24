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
// error: assignment of read-only lvalue of type `const int`
// std: c23
constexpr int cx = 1;
int main(void) { cx = 2; return cx; }
// ---
// error: 'constexpr' requires an initialized data declaration
// std: c23
constexpr int noinit;
int main(void) { return 0; }
// ---
// error: multiple storage classes in one declaration
// std: c23
extern constexpr int x = 1;
int main(void) { return x; }
// ---
// error: multiple storage classes in one declaration
// std: c23
typedef constexpr int T;
int main(void) { return 0; }
// ---
// error: multiple storage classes in one declaration
// std: c23
static thread_local constexpr int x = 1;
int main(void) { return x; }
// ---
// error: duplicate `constexpr`
// std: c23
constexpr constexpr int x = 1;
int main(void) { return x; }
// ---
// error: `register` storage class is not allowed at file scope
// std: c23
register constexpr int x = 1;
int main(void) { return x; }
// ---
// error: address of a `register` object requested
// std: c23
int main(void) { register constexpr int x = 1; return &x != 0; }

