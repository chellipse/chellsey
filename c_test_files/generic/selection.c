/* _Generic selections (C11 6.5.1.1): lvalue conversion, array/function decay,
   qualifier stripping, lvalue preservation, void results, ICEs, and nesting. */

typedef int my_int;

int side_effect(int *p) {
    *p = *p + 1;
    return *p;
}

void noop(void) {}

int helper(void) { return 42; }
int inc1(int x) { return x + 1; }

struct Pair {
    int a;
    long b;
};

union Num {
    int i;
    double d;
};

struct Pair make_pair(int a, long b) {
    struct Pair p = {a, b};
    return p;
}

#define TYPE_TAG(x) _Generic((x), \
    char: 1, \
    signed char: 2, \
    unsigned char: 3, \
    short: 4, \
    int: 5, \
    unsigned int: 6, \
    long: 7, \
    unsigned long: 8, \
    long long: 9, \
    float: 10, \
    double: 11, \
    int *: 12, \
    const int *: 13, \
    void *: 14, \
    default: 99)

int main(void) {
    int fails = 0;

    /* Basic scalar matching without integer promotions */
    char c = 1;
    signed char sc = 2;
    unsigned char uc = 3;
    short s = 4;
    int i = 5;
    unsigned int ui = 6u;
    long l = 7L;
    unsigned long ul = 8UL;
    long long ll = 9LL;

    if (TYPE_TAG(c) != 1) fails += 1;
    if (TYPE_TAG(sc) != 2) fails += 2;
    if (TYPE_TAG(uc) != 3) fails += 4;
    if (TYPE_TAG(s) != 4) fails += 8;
    if (TYPE_TAG(i) != 5) fails += 16;
    if (TYPE_TAG(ui) != 6) fails += 32;
    if (TYPE_TAG(l) != 7) fails += 64;
    if (TYPE_TAG(ul) != 8) fails += 128;
    if (TYPE_TAG(ll) != 9) fails += 256;
    if (TYPE_TAG(1.0f) != 10) fails += 512;
    if (TYPE_TAG(1.0) != 11) fails += 1024;
    if (TYPE_TAG('a') != 5) fails += 2048;

    /* Qualifiers dropped at top level, preserved on pointees */
    const int ci = 10;
    volatile int vi = 11;
    int *const cp = &i;
    const int *const cpc = &ci;
    void *vp = &i;
    if (TYPE_TAG(ci) != 5) fails += 1;
    if (TYPE_TAG(vi) != 5) fails += 1;
    if (TYPE_TAG(cp) != 12) fails += 1;
    if (TYPE_TAG(cpc) != 13) fails += 1;
    if (TYPE_TAG(vp) != 14) fails += 1;

    /* typedef matches underlying type */
    my_int mi = 0;
    if (_Generic(mi, int: 1, default: 2) != 1) fails += 1;
    if (_Generic(i, my_int: 1, default: 2) != 1) fails += 1;

    /* Array decay */
    int a[4];
    const int ca[4];
    int m[2][3];
    if (TYPE_TAG(a) != 12) fails += 1;
    if (TYPE_TAG(ca) != 13) fails += 1;
    if (_Generic(m, int (*)[3]: 1, int *: 2, default: 3) != 1) fails += 1;

    /* Function designator decays to function pointer; calling through _Generic */
    int (*fp)(int) = inc1;
    if (_Generic(helper, int (*)(void): 1, default: 2) != 1) fails += 1;
    if (_Generic(fp, int (*)(int): 1, int (*)(void): 2, default: 3) != 1) fails += 1;
    if (_Generic(inc1, int (*)(int): inc1, default: 0)(41) != 42) fails += 1;

    /* Struct and union selection, qualifier stripping, lvalue & rvalue member access */
    struct Pair p1 = {10, 20};
    const struct Pair cp1 = {30, 40};
    union Num u1 = { .i = 7 };
    if (_Generic(p1, struct Pair: 1, union Num: 2, default: 3) != 1) fails += 1;
    if (_Generic(cp1, struct Pair: 1, const struct Pair: 2, default: 3) != 1) fails += 1;
    if (_Generic(u1, struct Pair: 1, union Num: 2, default: 3) != 2) fails += 1;
    if (_Generic(struct Pair, struct Pair: 1, union Num: 2, default: 3) != 1) fails += 1;
    if (_Generic(const struct Pair, const struct Pair: 1, struct Pair: 2) != 1) fails += 1;
    _Generic(1, int: p1, long: cp1).a = 99;
    if (p1.a != 99) fails += 1;
    if (_Generic(1, int: make_pair(3, 4), default: p1).b != 4) fails += 1;
    struct Pair p2 = _Generic(1, int: make_pair(5, 6), default: p1);
    if (p2.a != 5 || p2.b != 6) fails += 1;

    /* Void controlling expression falls through to default */
    if (_Generic(noop(), int: 1, default: 2) != 2) fails += 1;

    /* Controlling expression and unselected branches are not evaluated */
    int count = 0;
    int r = _Generic(side_effect(&count),
        int: 77,
        long: side_effect(&count));
    if (r != 77 || count != 0) fails += 1;

    /* Selected expression preserves lvalue, array, and void */
    int x = 10;
    _Generic(x, int: x, long: l) = 25;
    if (x != 25) fails += 1;
    _Generic(x, int: x)++;
    if (x != 26) fails += 1;
    int *px = &_Generic(x, int: x);
    *px = 30;
    if (x != 30) fails += 1;
    if (sizeof(_Generic(x, int: a, long: i)) != sizeof(a)) fails += 1;
    _Generic(x, int: noop(), long: (void)0);

    /* Integer constant expression & nested _Generic */
    int arr[_Generic(1, int: _Generic(1.0, double: 5, default: 2), default: 1)];
    if (sizeof(arr) != 5 * sizeof(int)) fails += 1;

    /* default can appear anywhere in the association list */
    if (_Generic(1L, default: 42, int: 1) != 42) fails += 1;

    /* const int association never matches an expression operand */
    if (_Generic(ci, const int: 1, default: 2) != 2) fails += 1;

    return fails;
}
