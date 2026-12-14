// tbd: function types without a prototype are not yet supported
// std: c17
int main(void) { int (*f)(); return 0; }
// ---
// tbd: using a function declared without a prototype as a value is not yet supported
// std: c17
int f();
int main(void) { return f == f; }
// ---
// tbd: arithmetic on a pointer to a function is not yet supported
int f(void);
int main(void) { int (*p)(void) = f; p++; return 0; }
// ---
// error: incompatible types assigning `int (*)(int)` to `int (*)(void)`
int g(int);
int main(void) { int (*p)(void) = g; return 0; }
// ---
// error: incompatible types assigning `int (*)(const int *)` to `int (*)(int *)`
int g(const int *);
int main(void) { int (*p)(int *) = &g; return 0; }
// ---
// error: left operand of `=` is not assignable
int f(void);
int main(void) { *f = 0; return 0; }
// ---
// error: operand of `++`/`--` is not a modifiable lvalue
int f(void);
int main(void) { int (*p)(void) = f; (*p)++; return 0; }
// ---
// error: invalid application of `sizeof` to a function type
int f(void);
int main(void) { return sizeof *f; }
// ---
// error: comparison of incompatible types `int (*)(void)` and `int (*)(int)`
int f(void);
int g(int);
int main(void) { return f == g; }
// ---
// error: incompatible types assigning `int (*)(void)` to `int`
int f(void);
int main(void) { int x = f; return x; }
// ---
// error: `f` declared as a function returning an array
int f(void)[3];
int main(void) { return 0; }
// ---
// error: `f` declared as a function returning a function
int f(void)(void);
int main(void) { return 0; }
// ---
// tbd: file-scope variable declarations are not yet supported
int x;
int main(void) { return 0; }
// ---
// error: array type has incomplete element type
int main(void) { int a[2][]; return 0; }
// ---
// error: cast specifies array type `int[3]`
int main(void) { int x = (int[3])0; return x; }
// ---
// error: cast specifies function type
int main(void) { return (int ())0; }
// ---
// error: expected ')'
int main(void) { int (x; return 0; }
// ---
// error: expected an identifier
int main(void) { int *; return 0; }
// ---
// error: declaration of an array of `void`
int main(void) { void (*p)[3]; return 0; }
// ---
// error: incompatible types assigning `int (*)[3]` to `int (*)[2]`
int main(void) { int a[2][3]; int (*p)[2] = a; return 0; }
// ---
// error: incompatible types assigning `int (*)[2][3]` to `int (*)[3]`
int main(void) { int a[2][3]; int (*p)[3] = a; p = &a; return 0; }
// ---
// tbd: zero-length arrays are not yet supported
int (*g(void))[0];
int main(void) { return 0; }
// ---
// error: size of array is negative
int main(void) { int (*p)[-1]; return 0; }
// ---
// error: conflicting declaration of `f`
int f(int (*)[3], int);
int f(int (*m)[4], int n) { return n; }
int main(void) { return 0; }
// ---
// tbd: variadic functions are not yet supported
int f(int n, ...);
int main(void) { return 0; }
// ---
// error: redeclaration of `x`
void f(int x) { int x; }
int main(void) { return 0; }
// ---
// error: redeclaration of parameter `x`
int f(int x, int x);
int main(void) { return 0; }
// ---
// error: redeclaration of parameter `x`
int f(int (*g)(int x, int x));
int main(void) { return 0; }
// ---
// error: function `f` cannot have an initializer
int f(void) = 0;
int main(void) { return 0; }
// ---
// error: function `g` cannot have an initializer
int main(void) { int g(void) = 0; return 0; }
// ---
// error: expected ';'
int f(void), g(void) { return 0; }
int main(void) { return 0; }
// ---
// error: call to undeclared function `g`
int main(void) { { int g(int); } return g(1); }
// ---
// error: conflicting declaration of `g`
void f(void) { int g(int); }
int g(int a, int b) { return a + b; }
int main(void) { return 0; }
// ---
// error: conflicting declaration of `g`
int main(void) { int g = 1; int g(void); return 0; }
// ---
// error: conflicting declaration of `g`
void f(int g) { int g(void); }
int main(void) { return 0; }
// ---
// error: conflicting declaration of `g`
void f(void) { int (*g(void))[3]; }
int main(void) { int (*g(void))[4]; return 0; }
// ---
// error: left operand of `=` is not assignable
int f(void) { return 0; }
int main(void) { f = 0; return 0; }
// ---
// error: operand of `++`/`--` is not a modifiable lvalue
int f(void) { return 0; }
int main(void) { f++; return 0; }
// ---
// error: left operand of compound assignment is not assignable
int f(void) { return 0; }
int main(void) { f += 1; return 0; }
