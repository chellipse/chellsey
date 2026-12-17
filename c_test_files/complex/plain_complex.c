// A plain `_Complex` with no floating type specifier means `double
// _Complex`, as gcc and clang read it (a pedantic warning, an error under
// -pedantic-errors): in declarations, with qualifiers and storage classes
// in any order, in casts, `sizeof`, `_Generic`, compound literals,
// parameters, returns, typedefs, members, and under `_Atomic`.
#include <stdio.h>

typedef _Complex C;
static _Complex const k = 1.5;
_Complex g = 2.0 + 3.0i;

struct pair {
    _Complex z;
    int n;
};

static _Complex twice(_Complex z) {
    return z * 2;
}

static double sum(int n, const _Complex *v) {
    double s = 0;
    for (int i = 0; i < n; i++)
        s += __real__ v[i] + __imag__ v[i];
    return s;
}

static void show(const char *what, double _Complex z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

int main(void) {
    printf("sizes %zu %zu %zu\n", sizeof(_Complex), sizeof(C), sizeof(struct pair));
    printf("align %zu\n", _Alignof(_Complex));
    printf("generic %d %d\n", _Generic((_Complex)1, double _Complex: 1, default: 0),
           _Generic(k, double _Complex: 1, default: 0));
    _Complex volatile v = g;
    const _Complex static s = 4.0i;
    C c = (_Complex)7 + g;
    show("k", k);
    show("v", v);
    show("s", s);
    show("c", c);
    show("twice", twice(g));
    show("lit", (_Complex){0.5});
    _Complex arr[3] = {1.0, 2.0i, 3.0 + 4.0i};
    printf("sum %a\n", sum(3, arr));
    struct pair p = {1.0 - 1.0i, 2};
    p.z *= p.n;
    show("p.z", p.z);
    _Atomic _Complex a = 5.0;
    a += 1.0i;
    show("a", a);
    _Complex (*fp)(_Complex) = twice;
    show("fp", fp(1.0i));
    return 0;
}
