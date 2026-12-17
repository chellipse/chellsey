/* A structure or union may be incomplete in a function declarator
   (C17 6.7.6.3p12): only the definition and calls need it complete.
   Declarations, function pointer objects, members, casts and arrays of
   such pointers all come before the type is completed here. */
#include <stdarg.h>

struct S;
union U;

struct S make(int);
int take(struct S s);
union U umake(long);
long utake(union U);
struct S (*maker)(int);
int (*taker)(struct S);

struct Holder {
    struct S (*make)(int);
    int (*take)(struct S);
};

static struct S (*table[2])(int);
typedef struct S Fn(int);

static int locals_before_completion(void) {
    struct S (*one)(int) = 0;
    struct S (*many[3])(int) = {0};
    union U (*(*nested)(void))(long) = 0;
    return one == 0 && many[2] == 0 && nested == 0;
}

static long via_varargs(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long (*f)(union U) = va_arg(ap, long (*)(union U));
    union U (*g)(long) = va_arg(ap, union U (*)(long));
    va_end(ap);
    return n == 0 && f == utake && g == umake;
}

struct S { int a, b; };
union U { long l; char c[3]; };

struct S make(int x) { struct S s = {x, x * 2}; return s; }
int take(struct S s) { return s.a + s.b; }
union U umake(long l) { union U u; u.l = l; return u; }
long utake(union U u) { return u.l; }

static struct S twice(int x) { return make(2 * x); }

int main(void) {
    maker = make;
    taker = take;
    struct Holder h = { make, take };
    table[0] = make;
    table[1] = twice;
    Fn *named = make;
    struct S (*lit)(int) = (struct S (*)(int)){0};
    if (lit) return 1;
    lit = (struct S (*)(int))table[1];
    int r = 0;
    r += take(make(1)) == 3;
    r += taker(maker(2)) == 6;
    r += h.take(h.make(3)) == 9;
    r += take(table[1](2)) == 12;
    r += take(named(5)) == 15;
    r += take(lit(1)) == 6;
    r += utake(umake(42)) == 42;
    r += via_varargs(0, utake, umake) == 1;
    r += locals_before_completion();
    return r == 9 ? 0 : 10 + r;
}
