// error: `auto` type inference requires C23
// std: c17
int main(void) { auto x = 1; return x; }
// ---
// error: `auto` type inference requires C23
// std: gnu17
int main(void) { auto x = 1; return x; }
// ---
// error: `auto` declaration requires an initializer
// std: c23
int main(void) { auto x; return 0; }
// ---
// error: `auto` declaration must have a single declarator
// std: c23
int main(void) { auto x = 1, y = 2; return x + y; }
// ---
// error: `auto` declarator must be a plain identifier
// std: c23
int main(void) { int x = 1; auto *p = &x; return *p; }
// ---
// error: `auto` declarator must be a plain identifier
// std: c23
int main(void) { auto a[3]; return 0; }
// ---
// error: `auto` type inference is not allowed here
// std: c23
int main(void) { auto f(void); return 0; }
// ---
// error: `auto` type inference is not allowed on a parameter
// std: c23
int f(auto x) { return x; }
int main(void) { return f(1); }
// ---
// error: `auto` type inference is not allowed on a function
// std: c23
auto f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: cannot use `auto` object `x` in its own initializer
// std: c23
int main(void) { auto x = x; return x; }
// ---
// error: cannot use `auto` object `x` in its own initializer
// std: c23
int main(void) { int x = 5; { auto x = x; return x; } }
// ---
// error: cannot use `auto` object `x` in its own initializer
// std: c23
int main(void) { int x = 5; { auto x = sizeof(x); return (int)x; } }
// ---
// error: cannot infer `auto` type from `void` expression
// std: c23
void f(void) {}
int main(void) { auto x = f(); return 0; }
// ---
// error: assignment of read-only lvalue
// std: c23
int main(void) { const auto x = 1; x = 2; return x; }
// ---
// error: address of a `register` object requested
// std: c23
int main(void) { register auto x = 1; return *&x; }
// ---
// error: invalid use of `restrict`
// std: c23
int main(void) { restrict auto x = 1; return x; }
// ---
// error: storage class specifier in a type name
// std: c23
int main(void) { return (int)sizeof(auto); }
// ---
// error: multiple storage classes in one declaration
// std: c23
int main(void) { auto auto x = 1; return x; }
// ---
// error: multiple storage classes in one declaration
// std: c23
int main(void) { typedef auto x = 1; return 0; }
// ---
// error: tag defined in `auto` initializer
// std: c23
void f(void) { auto s = (struct S { int x; }){1}; }
// ---
// error: tag defined in `auto` initializer
// std: c23
void f(void) { auto u = (union { int x; }){1}; }
// ---
// error: tag defined in `auto` initializer
// std: c23
auto e = (enum E { ZERO })ZERO;
// ---
// error: tag declared in `auto` initializer
// std: c23
void f(void) { auto p = (struct S *)0; }
