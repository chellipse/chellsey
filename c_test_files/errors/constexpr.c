// error: initializer element is not constant
// std: c23
int f(int n) { constexpr int x = n; return x; }
int main(void) { return f(1); }
// ---
// error: initializer element is not constant
// std: c23
struct S { int a; };
int f(int n) { constexpr struct S s = { n }; return s.a; }
int main(void) { return f(1); }
// ---
// error: initializer element is not constant
// std: c23
int f(int n) { constexpr auto x = n; return x; }
int main(void) { return f(1); }
// ---
// error: initializer element is not constant
// std: c23
int f(int n) { return (register constexpr int){ n }; }
int main(void) { return f(1); }
// ---
// error: initializer element is not constant
// std: c23
struct S { int a; };
int f(struct S in) { constexpr struct S s = in; return s.a; }
int main(void) { struct S s = { 1 }; return f(s); }
// ---
// error: initializer element is not constant
// std: c23
int f(double x) { constexpr _Complex double z = x; return (int)__real__ z; }
int main(void) { return f(1.0); }
// ---
// error: 'constexpr' initializer not representable in type of object
// std: c23
constexpr signed char c = 1000;
int main(void) { return c; }
// ---
// error: 'constexpr' initializer not representable in type of object
// std: c23
constexpr unsigned int u = -1;
int main(void) { return (int)u; }
// ---
// error: 'constexpr' initializer not representable in type of object
// std: c23
constexpr bool b = 2;
int main(void) { return b; }
// ---
// error: 'constexpr' initializer not representable in type of object
// std: c23
constexpr float f = 0.1;
int main(void) { return (int)f; }
// ---
// error: 'constexpr' initializer not representable in type of object
// std: c23
constexpr float f = 16777217;
int main(void) { return (int)f; }
// ---
// error: 'constexpr' initializer not representable in type of object
// std: c23
struct B { int x : 3; };
constexpr struct B b = { 10 };
int main(void) { return b.x; }
// ---
// error: 'constexpr' initializer not representable in type of object
// std: c23
int main(void) { return (int)(constexpr unsigned int){ -1 }; }
// ---
// error: 'constexpr' integer initializer is not an integer constant expression
// std: c23
constexpr int x = 1.5;
int main(void) { return x; }
// ---
// error: 'constexpr' integer initializer is not an integer constant expression
// std: c23
constexpr int x = 2.0;
int main(void) { return x; }
// ---
// error: 'constexpr' integer initializer is not an integer constant expression
// std: c23
constexpr bool b = nullptr;
int main(void) { return b; }
// ---
// error: 'constexpr' pointer initializer is not null
// std: c23
static int g = 1;
struct P { int *p; };
constexpr struct P p = { &g };
int main(void) { return p.p != 0; }
// ---
// error: 'constexpr' pointer initializer is not null
// std: c23
constexpr auto p = "hello";
int main(void) { return p[0]; }
// ---
// error: invalid qualifiers for 'constexpr' object
// std: c23
constexpr volatile int x = 1;
int main(void) { return x; }
// ---
// error: invalid qualifiers for 'constexpr' object
// std: c23
constexpr _Atomic int x = 1;
int main(void) { return x; }
// ---
// error: invalid qualifiers for 'constexpr' object
// std: c23
constexpr int * restrict p = nullptr;
int main(void) { return p != 0; }
// ---
// error: invalid qualifiers for 'constexpr' object
// std: c23
constexpr volatile int a[2] = { 1, 2 };
int main(void) { return a[0]; }
// ---
// error: invalid qualifiers for field of 'constexpr' object
// std: c23
struct V { volatile int x; };
constexpr struct V v = { 1 };
int main(void) { return v.x; }
// ---
// error: invalid qualifiers for field of 'constexpr' object
// std: c23
struct A { _Atomic int x; };
constexpr struct A a = { 1 };
int main(void) { return a.x; }
// ---
// error: invalid qualifiers for 'constexpr' object
// std: c23
int main(void) { return (constexpr volatile int){ 1 }; }
// ---
// error: 'constexpr' object cannot have a variably modified type
// std: c23
int f(int n) { constexpr int (*p)[n] = nullptr; return p != 0; }
int main(void) { return f(3); }
// ---
// error: initializer element is not constant
// std: c23
union U { int i; float f; };
constexpr union U u = { .f = 1.5f };
constexpr int bad = u.i;
int main(void) { return bad; }
// ---
// error: expression in static assertion is not an integer constant expression
// std: c23
union U { int i; struct { short lo, hi; } s; };
constexpr union U u = { .i = 0x10002 };
static_assert(u.s.lo == 2);
int main(void) { return 0; }
// ---
// error: expression in static assertion is not an integer constant expression
// std: c23
union U { int i; struct { short lo, hi; } s; };
constexpr union U u = {};
static_assert(u.s.hi == 0);
int main(void) { return 0; }
// ---
// error: initializer element is not constant
// std: c23
union U { int i; float f; };
struct W { int k; union U u; };
int main(void) {
  constexpr struct W w = { 1, { .i = 3 } };
  constexpr int y = w.u.f;
  return y;
}
// ---
// error: initializer element is not constant
// std: c23
union U { int i; float f; };
constexpr union U u = { .f = 1.5f };
constexpr union U u2 = u;
constexpr int h = u2.i;
int main(void) { return h; }
// ---
// error: expression in static assertion is not an integer constant expression
// std: c23
constexpr int arr[3] = { 1, 2, 3 };
static_assert(arr[1] == 2);
int main(void) { return 0; }
// ---
// error: initializer element is not constant
// std: c23
struct S { int a, b; };
struct S s1 = { 1, 2 };
constexpr struct S s2 = s1;
int main(void) { return s2.a; }
