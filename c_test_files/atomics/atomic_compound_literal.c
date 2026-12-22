// Atomic compound literals at block scope: reading one performs an
// atomic load and lvalue conversion produces the unqualified value type.
#include <stdatomic.h>
#include <stdio.h>

struct Pair {
    int a;
    int b;
};

static short load_auto(void) {
    short cl = (_Atomic int){ 77 };
    return cl;
}

static short load_static(void) {
    short cl = (static _Atomic int){ 88 };
    return cl;
}

static int generic_types(void) {
    int v = _Generic((_Atomic int){ 77 }, int: 1, default: 0);
    int p = _Generic(&(_Atomic int){ 77 }, _Atomic int *: 2, default: 0);
    int s = _Generic((_Atomic struct Pair){ 1, 2 }, struct Pair: 4, default: 0);
    return v + p + s;
}

int main(void) {
    int x = 5;
    short a = load_auto();
    short b = load_static();
    long lv = (_Atomic short){ -12 };
    double dv = (_Atomic float){ 1.5f };
    int sum = (_Atomic int){ x + 10 } + 5;
    int inc = ++(_Atomic int){ 10 };
    int post = (_Atomic int){ 10 }++;
    int add = ((_Atomic int){ 10 } += 5);

    _Atomic int *ap = &(_Atomic int){ 40 };
    *ap += 2;
    int loaded = atomic_load(ap);

    struct Pair sp = (_Atomic struct Pair){ 3, 4 };

    printf("%d %d %d %ld %.1f %d %d %d %d %d %d %d\n",
           (int)a, (int)b, generic_types(), lv, dv,
           sum, inc, post, add, loaded, sp.a, sp.b);
    return 0;
}
