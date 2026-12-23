// std: c23
/* C23 `auto` type inference (N3220 6.7.10): scalars, floating-point, pointers,
   array decay, qualifier stripping/addition, register/alignas combinations,
   nullptr, bool, char without promotion, and for-init. */

struct shape { int w; int h; };
struct shape make_shape(void) { struct shape s = {8, 9}; return s; }
int seven(void) { return 7; }

/* File-scope inference (6.7.10 applies at file scope too). */
auto file_g = 5;
static auto file_s = 40;
static auto file_d = 2.5;


int main(void) {
    int fails = 0;

    /* Integer and floating-point literals */
    auto i = 42;
    auto u = 7u;
    auto l = 100L;
    auto ll = 200LL;
    auto f = 1.5f;
    auto d = 2.25;
    auto b = true;
    auto np = (void *)nullptr;

    if (_Generic(i, int: 0, default: 1)) fails += 1;
    if (_Generic(u, unsigned int: 0, default: 1)) fails += 2;
    if (_Generic(l, long: 0, default: 1)) fails += 4;
    if (_Generic(ll, long long: 0, default: 1)) fails += 8;
    if (_Generic(f, float: 0, default: 1)) fails += 16;
    if (_Generic(d, double: 0, default: 1)) fails += 32;
    if (_Generic(b, bool: 0, default: 1)) fails += 64;
    if (_Generic(np, void *: 0, default: 1)) fails += 128;

    if (i != 42 || u != 7u || l != 100L || ll != 200LL) fails += 1;
    if (f != 1.5f || d != 2.25 || !b || np != 0) fails += 1;

    /* Narrow integer does NOT undergo integer promotion */
    char c = 5;
    short s = 9;
    auto ac = c;
    auto as = s;
    if (_Generic(ac, char: 0, default: 1) || ac != 5) fails += 1;
    if (_Generic(as, short: 0, default: 1) || as != 9) fails += 1;

    /* Lvalue conversion drops top-level const, preserves pointee const */
    const int ci = 12;
    auto m = ci;
    m = 34; /* modifiable because top-level const was dropped */
    if (m != 34) fails += 1;

    const int *cp = &ci;
    auto p = cp;
    if (_Generic(p, const int *: 0, int *: 1, default: 2)) fails += 1;
    if (*p != 12) fails += 1;

    /* Explicit qualifiers apply to the inferred type */
    auto const ca = 10;
    auto volatile va = 30;
    if (ca + va != 40) fails += 1;

    /* Array decays to pointer */
    int arr[4];
    arr[0] = 11;
    arr[1] = 22;
    auto ap = arr;
    if (_Generic(ap, int *: 0, default: 1)) fails += 1;
    if (ap[0] != 11 || ap[1] != 22) fails += 1;

    /* `register auto` and `alignas(N) auto` */
    register auto rx = 99;
    alignas(64) auto ax = 55L;
    if (rx != 99 || ax != 55L) fails += 1;
    if (((unsigned long)&ax & 63UL) != 0) fails += 1;

    /* `for` loop initializer */
    auto sum = 0;
    for (auto k = 1; k <= 5; k++) {
        sum += k;
    }
    if (sum != 15) fails += 1;

    /* Struct, float, and function-pointer initializers */
    struct shape sh = {2, 3};
    auto ash = sh;
    if (ash.w != 2 || ash.h != 3) fails += 1;
    ash.w = 40;
    if (sh.w != 2) fails += 1;
    auto am = make_shape();
    if (am.w != 8 || am.h != 9) fails += 1;
    auto af = 2.5f;
    if (_Generic(af, float: 0, default: 1) || af != 2.5f) fails += 1;
    auto fp1 = seven;
    auto fp2 = &seven;
    if (_Generic(fp1, int (*)(void): 0, default: 1)) fails += 1;
    if (fp1() != 7 || fp2() != 7) fails += 1;
    alignas(64) auto astruct = sh;
    if (((unsigned long)&astruct & 63UL) != 0) fails += 1;
    if (file_g != 5 || file_s != 40 || file_d != 2.5) fails += 1;
    if (_Generic(file_g, int: 0, default: 1)) fails += 1;
    if (_Generic(file_d, double: 0, default: 1)) fails += 1;

    return fails;
}
