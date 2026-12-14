// error: initializer element is not constant
int x = 1;
int y = x;
int main(void) { return y; }
// ---
// error: initializer element is not constant
int main(void) { int l = 0; static int *p = &l; return *p; }
// ---
// error: initializer element is not constant
int f(void);
int x = f();
int main(void) { return x; }
// ---
// error: initializer element is not constant
int a[3];
int n = (int)(long)&a[1];
int main(void) { return n; }
// ---
// error: redefinition of `x`
int x = 1;
int x = 2;
int main(void) { return x; }
// ---
// error: conflicting types for `x`
int x;
long x;
int main(void) { return 0; }
// ---
// error: conflicting types for `a`
int a[2];
extern int a[3];
int main(void) { return 0; }
// ---
// error: static declaration of `x` follows non-static declaration
int x;
static int x;
int main(void) { return 0; }
// ---
// error: non-static declaration of `x` follows static declaration
static int x;
int x;
int main(void) { return 0; }
// ---
// error: static declaration of `f` follows non-static declaration
int f(void);
static int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: `x` has both `extern` and initializer
int main(void) { extern int x = 1; return x; }
// ---
// error: invalid storage class `static` for a block-scope function declaration
int main(void) { static int f(void); return 0; }
// ---
// error: conflicting declaration of `f`
int f;
int f(void);
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
int f(void);
int main(void) { extern int f; return 0; }
// ---
// error: array size missing in `a`
static int a[];
int main(void) { return 0; }
// ---
// error: array size missing in `a`
int main(void) { static int a[]; return 0; }
// ---
// error: redeclaration of `x`
int main(void) { int x = 0; static int x; return x; }
// ---
// error: redeclaration of `x`
int main(void) { int x = 0; extern int x; return x; }
// ---
// error: assignment of read-only lvalue
const int c = 1;
int main(void) { c = 2; return c; }
// ---
// error: invalid initializer for array `a`
int a[2] = 0;
int main(void) { return 0; }
// ---
// error: initializer element is not constant
int x = 1;
int a[2] = {1, x};
int main(void) { return a[0]; }
// ---
// error: initializer element is not constant
struct p { int x, y; };
int main(void) { int l = 1; static struct p v = {.y = l}; return v.x; }
// ---
// error: initializer element is not constant
struct p { int x, y; };
struct p a = {1, 2};
struct p b = a;
int main(void) { return b.x; }
// ---
// error: initializer element is not constant
struct p { int x, y; };
struct q { struct p in; int z; };
struct p a = {1, 2};
struct q b = {a, 3};
int main(void) { return b.z; }
// ---
// error: excess elements in array initializer
int a[2] = {1, 2, 3};
int main(void) { return a[0]; }
// ---
// error: zero or negative size array `a`
int a[] = {};
int main(void) { return 0; }
// ---
// error: storage size of `s` isn't known
struct never;
struct never s;
int main(void) { return 0; }
// ---
// error: invalid application of `sizeof` to incomplete type `int[]`
extern int a[];
int main(void) { return (int)sizeof a; }
// ---
// error: called object `g` is not a function
int g;
int main(void) { return g(); }
// ---
// tbd: `section` attribute is not yet supported
int g __attribute__((section(".mine"))) = 1;
int main(void) { return g; }
// ---
// tbd: `weak` attribute is not yet supported
__attribute__((weak)) int g;
int main(void) { return g; }
// ---
// tbd: `aligned` attribute is not yet supported
static int g __attribute__((aligned(64)));
int main(void) { return g; }
// ---
// tbd: `aligned` attribute is not yet supported
int main(void) { static int g __attribute__((aligned(64))); return g; }
// ---
// error: conflicting types for `g`
typedef long T;
int g;
extern T g;
int main(void) { return 0; }
// ---
// tbd: `extern void` objects are not yet supported
extern void v;
int main(void) { return 0; }
// ---
// tbd: `thread_local` declarations are not yet supported
_Thread_local int t;
int main(void) { return t; }
// ---
// tbd: object too large to initialize
/* A nonzero initializer of an object far past the size this compiler
   materializes for initialized data is a clean diagnostic, not an
   allocation attempt; the same declaration with an all-zero
   initializer is ordinary zero-filled storage (see
   storage/large_zero_static.c). */
int a[68414056839] = {1};
int main(void) { return a[0]; }
