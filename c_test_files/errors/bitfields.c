// error: width of `a` exceeds its type
struct s { int a : 33; };
int main(void) { return 0; }
// ---
// error: width of `a` exceeds its type
struct s { long a : 65; };
int main(void) { return 0; }
// ---
// error: width of `a` exceeds its type
enum small { A, B };
struct s { enum small a : 40; };
int main(void) { return 0; }
// ---
// error: width of `c` exceeds its type
struct s { char c : 9; };
int main(void) { return 0; }
// ---
// error: width of `b` exceeds its type
struct s { _Bool b : 2; };
int main(void) { return 0; }
// ---
// error: width of `<anonymous>` exceeds its type
struct s { int a; short : 17; };
int main(void) { return 0; }
// ---
// error: negative width in bit-field `a`
struct s { int a : -1; };
int main(void) { return 0; }
// ---
// error: negative width in bit-field `<anonymous>`
struct s { int a; unsigned : 2 - 3; };
int main(void) { return 0; }
// ---
// error: zero width for bit-field `a`
struct s { int b; int a : 0; };
int main(void) { return 0; }
// ---
// error: bit-field `a` width not an integer constant expression
int n = 3;
struct s { int a : n; };
int main(void) { return 0; }
// ---
// error: bit-field `a` width not an integer constant expression
struct s { int a : 2.0; };
int main(void) { return 0; }
// ---
// error: bit-field `f` has invalid type `float`
struct s { float f : 3; };
int main(void) { return 0; }
// ---
// error: bit-field `p` has invalid type `int *`
struct s { int *p : 3; };
int main(void) { return 0; }
// ---
// error: bit-field `in` has invalid type `struct t`
struct t { int x; };
struct s { struct t in : 3; };
int main(void) { return 0; }
// ---
// error: bit-field `e` has incomplete type `enum e`
enum e;
struct s { enum e e : 2; };
int main(void) { return 0; }
// ---
// error: `alignas` cannot be applied to bit-field `a`
struct s { _Alignas(8) int a : 3; };
int main(void) { return 0; }
// ---
// error: duplicate member `a`
struct s { int a : 3; unsigned a : 2; };
int main(void) { return 0; }
// ---
// error: cannot take the address of a bit-field
struct s { int a : 3; };
int main(void) { struct s v = {1}; int *p = &v.a; return *p; }
// ---
// error: `sizeof` applied to a bit-field
struct s { unsigned a : 3; };
int main(void) { struct s v = {1}; return sizeof v.a; }
// ---
// error: `sizeof` applied to a bit-field
struct s { _Bool b : 1; };
int main(void) { struct s v = {1}; struct s *p = &v; return sizeof(p->b); }
// ---
// error: cannot apply `offsetof` to bit-field `a`
struct s { int x; int a : 3; };
int main(void) { return __builtin_offsetof(struct s, a); }
// ---
// error: excess elements in scalar initializer
struct s { int a : 3; };
int main(void) { struct s v = {{1, 2}}; return v.a; }
// ---
// error: initializer element is not constant
int f(void);
struct s { int a : 3; } v = {f()};
int main(void) { return v.a; }
