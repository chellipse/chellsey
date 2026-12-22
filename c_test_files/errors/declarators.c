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
// ---
// error: conflicting declaration of `f`
// std: c17
int f();
int f(char c) { return c; }
int main(void) { return f(1); }
// ---
// error: incompatible types assigning `int (*)(float)` to `int (*)()`
// std: c17
int h(float x) { return (int)x; }
int main(void) { int (*p)() = h; return p(1); }
// ---
// error: incompatible types assigning `int (*)(int, ...)` to `int (*)()`
// std: c17
int vf(int n, ...) { return n; }
int main(void) { int (*p)() = vf; return p(1); }
// ---
// error: `f` takes 2 argument(s), but 1 given
// std: c17
int f();
int f(int a, int b);
int main(void) { return f(1); }
// ---
// tbd: asm label cannot be empty
/* GCC accepts an empty GNU asm label under -fsyntax-only (and even under -c
   for an unused extern declaration, only failing in the assembler once a
   symbol is actually emitted), while Clang rejects it directly; run.py has no
   clang-only rejection header, so `tbd:` matches GCC's -fsyntax-only
   acceptance. */
int f __asm__("");
int main(void) { return 0; }
// ---
// tbd: asm label cannot be empty
int x __asm__("\0extra") = 3;
int main(void) { return 0; }
// ---
// tbd: asm label cannot be empty
extern int f(void) __asm__("");
int main(void) { return 0; }
// ---
// tbd: asm label cannot be empty
int main(void) { static int x __asm__(""); return x; }
// ---
// tbd: asm label cannot be empty
int main(void) { extern int x __asm__(""); return x; }
// ---
// tbd: asm label cannot be empty
int main(void) { extern int f(void) __asm__(""); return f(); }
// ---
// tbd: asm label cannot be empty
int f __asm__("" "");
int main(void) { return 0; }
