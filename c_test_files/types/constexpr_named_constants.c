// flags: -std=c23
// Floating, structure, and union `constexpr` objects and compound
// literal constants as named constants (N3220 6.6p7-p8): folded into
// other constant initializers, integer constant expressions (directly
// for integer members, through a cast for floating ones), and static
// initializers, while reads elsewhere still see the object.
#include <stdio.h>

struct S { int a, b; };
struct T { int x; double d; struct S in; };
union U { int i; float f; struct { short lo, hi; } s; };
struct W { int k; union U u; };
struct B { int x : 3; unsigned y : 5; };

constexpr double d1 = 1.5;
constexpr double d2 = d1 + 2.5;
constexpr double d3 = d1;
constexpr float f1 = 2.5f;
constexpr double fd = f1 + d1;
constexpr long double ld = 1.25L;
constexpr long double ld2 = ld * 2;
constexpr struct S s1 = { 3, 4 };
constexpr struct S s2 = s1;
constexpr int x = s1.a + s1.b;
static_assert(s1.a == 3);
constexpr struct T t = { 10, 2.5, { 5, 6 } };
static_assert(t.x == 10);
static_assert(t.in.b == 6);
constexpr struct S s3 = t.in;
constexpr double td = t.d * 2;
enum { E = (constexpr int){ 7 }, F = (int)d2, G = (int)(constexpr double){ 9.75 } };
static_assert((constexpr int){ 7 } == 7);
static_assert((int)d2 == 4);
int arr[(int)d1 + t.in.a];
static struct S plain = s1;
constexpr union U u = { .f = 1.5f };
constexpr float uf = u.f;
constexpr union U u2 = u;
constexpr float uf2 = u2.f;
constexpr union U uz = {};
static_assert(uz.i == 0);
constexpr union U us = { .s = { 2, -3 } };
static_assert(us.s.lo == 2 && us.s.hi == -3);
constexpr struct W w = { 1, { .i = 3 } };
static_assert(w.u.i == 3);
constexpr struct W w2 = { 2, u };
constexpr float wf = w2.u.f;
constexpr struct B bf = { -2, 17 };
static_assert(bf.x == -2 && bf.y == 17);
static_assert(bf.y - 20 < 0);
static struct W wcopy = w;
constexpr bool flag = s1.b > s1.a;
constexpr _Complex double z = 1.0;
constexpr _Complex double z2 = z;
constexpr auto ad = 1.5;
constexpr double ad2 = ad * 2;
constexpr auto as = t;
constexpr double asd = as.d + as.in.a;

static int pick(int v) {
  switch (v) {
  case s1.a:
    return 30;
  case t.in.b * 2:
    return 120;
  default:
    return -1;
  }
}

// a function's `constexpr` locals are still distinct objects per call
static const struct S *frame(int depth, const struct S *outer) {
  constexpr struct S ls = { 7, 8 };
  if (depth == 0)
    return outer == &ls ? nullptr : &ls;
  return frame(depth - 1, &ls);
}

int main(void) {
  constexpr double l1 = 0.25;
  constexpr double l2 = l1 * 4;
  constexpr struct S ls = { 7, 8 };
  constexpr struct S ls2 = ls;
  constexpr int lx = ls.a * ls.b;
  static_assert(ls.b == 8);
  static struct S st = ls;
  constexpr union U lu = { .s = { 5, 6 } };
  constexpr struct W lw = { 9, lu };
  static_assert(lw.u.s.hi == 6);
  constexpr float lf = (constexpr float){ 0.5f } + l1;
  int a2[ls.a];
  // a runtime read of an inactive member is ordinary type punning
  constexpr struct W pun = { 1, { .i = 0x3fc00000 } };
  constexpr auto la = 2.5;
  constexpr double lb = la + 1;
  constexpr auto lss = ls;
  constexpr int li = lss.a + (int)lb;
  volatile int sink = lx;
  printf("%g %g %g %Lg %d %d %d\n", d2, d3, fd, ld2, s2.a, s2.b, x);
  printf("%d %d %g %d %d %d\n", s3.a, s3.b, td, E, F, G);
  printf("%zu %d %d %g %g\n", sizeof arr, plain.a, plain.b, uf, uf2);
  printf("%g %d %d %d %d\n", wf, wcopy.k, wcopy.u.i, flag, sink);
  printf("%d %d %d\n", pick(3), pick(12), pick(5));
  printf("%g %d %d %d %d %zu\n", l2, ls2.a, ls2.b, st.a, st.b, sizeof a2);
  printf("%d %g %g\n", lw.k, lf, pun.u.f);
  printf("%g %g %g %d\n", __real__ z2, ad2, asd, li);
  printf("%d\n", frame(3, nullptr) != nullptr);
  return 0;
}
