// tbd: function pointers are not yet supported
int main(void) { int (*f)(int); return 0; }
// ---
// tbd: function pointers are not yet supported
int f(int g(int));
int main(void) { return 0; }
// ---
// tbd: function pointers are not yet supported
int (*f(void))(int);
int main(void) { return 0; }
// ---
// error: `f` declared as a function returning an array
int f(void)[3];
int main(void) { return 0; }
// ---
// tbd: local function declarations are not yet supported
int main(void) { int g(void); return 0; }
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
// tbd: more than 6 parameters are not yet supported
int f(int a, int b, int c, int d, int e, int g, int h) { return a + h; }
int main(void) { return 0; }
// ---
// tbd: more than 6 parameters are not yet supported
int f(int a, int b, int c, int d, int e, int g, int h);
int main(void) { return f(1, 2, 3, 4, 5, 6, 7); }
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
