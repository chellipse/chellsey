// error: redefinition of typedef `T` with different type
typedef int T;
typedef long T;
int main(void) { return 0; }
// ---
// error: redefinition of typedef `A` with different type
typedef int A[];
typedef int A[3];
int main(void) { return 0; }
// ---
// error: typedef `T` cannot have an initializer
typedef int T = 3;
int main(void) { return 0; }
// ---
// error: storage class `typedef` is not allowed on a parameter
int f(typedef int T) { return 0; }
int main(void) { return 0; }
// ---
// error: multiple storage classes in one declaration
typedef static int T;
int main(void) { return 0; }
// ---
// error: redeclaration of `T`
int main(void) { typedef int T; int T = 1; return T; }
// ---
// error: redeclaration of `T`
int main(void) { int T = 1; typedef int T; return T; }
// ---
// error: array size missing in `a`
typedef int A[];
int main(void) { A a; return 0; }
// ---
// error: array type has incomplete element type
typedef int A[];
int main(void) { A a[3]; return 0; }
// ---
// error: cast specifies array type
typedef int A[3];
int main(void) { return (A)0; }
// ---
// error: invalid application of `sizeof` to incomplete type
typedef int A[];
int main(void) { return sizeof(A); }
// ---
// error: assignment of read-only lvalue
typedef int *P;
int main(void) { int x = 1; const P p = &x; p = &x; return *p; }
// ---
// error: incompatible types assigning `const int *` to `int *`
typedef int A[3];
int main(void) { const A a; int *p = a; return p[0]; }
// ---
// error: a typedef name cannot combine with other type specifiers
typedef int T;
int main(void) { T int x = 1; return x; }
// ---
// error: is a typedef name, not an object
typedef int T;
int main(void) { return T; }
// ---
// error: function `f` cannot have an initializer
typedef int F(void);
F f = 3;
int main(void) { return 0; }
// ---
// error: a `typedef` cannot define a function
typedef int F(void) { return 0; }
int main(void) { return 0; }
// ---
// error: declaration must declare an identifier
typedef int T;
T;
int main(void) { return 0; }
// ---
// error: expected ';'
int main(void) { for (typedef int U;;) { return 3; } U x = 1; return x; }
// ---
// error: expected ';'
typedef int T;
int main(void) { T T = (T)5; return T; }
// ---
// tbd: function pointers are not yet supported (TBD)
typedef int F(int);
int f(F h) { return h(2); }
int main(void) { return 0; }
// ---
// tbd: variable-length arrays are TBD
int main(void) { int n = 2; typedef int V[n]; return 0; }
