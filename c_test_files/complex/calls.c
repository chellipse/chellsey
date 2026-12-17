// std: gnu17
// float _Complex and double _Complex across calls: parameters, returns,
// function pointers, variadic arguments and va_arg, and records holding
// complex members; old-style definitions (hence gnu17: clang drops them
// in C23) pass them unpromoted.
#include <stdarg.h>
#include <stdio.h>

typedef float _Complex fc;
typedef double _Complex dc;

static void show(const char *what, dc z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

static fc fneg(fc z) { return -z; }
static dc dswap(dc z) { return __builtin_complex(__imag__ z, __real__ z); }
static dc many(dc a, fc b, double c, dc d, fc e, dc f, dc g, dc h) {
    return a + b + c + d + e + f + g + h;
}
static dc mixed(int i, dc a, long l, fc b, float x) { return a + b + (i + l + x); }

struct Pair {
    fc a;
    fc b;
};
struct Box {
    dc z;
};
struct Tagged {
    int tag;
    fc z;
};

static struct Pair pair_scale(struct Pair p, float k) {
    struct Pair r = {p.a * k, p.b * k};
    return r;
}
static struct Box box_conj(struct Box b) {
    b.z = ~b.z;
    return b;
}
static struct Tagged tagged(int tag, fc z) {
    struct Tagged t = {tag, z};
    return t;
}

static dc vsum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    dc s = 0;
    for (int i = 0; i < n; i++) {
        if (i % 2)
            s += va_arg(ap, fc);
        else
            s += va_arg(ap, dc);
    }
    va_end(ap);
    return s;
}

static dc old_style(a, b, c) fc a;
dc b;
float c;
{ return a + b + c; }

int main(void) {
    fc f = fneg(1.5f - 2.5fi);
    printf("fneg: %a %a\n", (double)__real__ f, (double)__imag__ f);
    show("dswap", dswap(1.0 + 2.0i));
    show("many", many(1, 2.0fi, 3, 4.0i, 5, 6.0i, 7, 8.0i));
    show("mixed", mixed(1, 2.0i, 3, 4.0f + 0.5fi, 0.25f));

    struct Pair p = pair_scale((struct Pair){1.0f + 1.0fi, 2.0f}, 3);
    printf("pair: %a %a %a %a\n", (double)__real__ p.a, (double)__imag__ p.a,
           (double)__real__ p.b, (double)__imag__ p.b);
    struct Box b = box_conj((struct Box){-1.0 + 4.0i});
    show("box", b.z);
    struct Tagged t = tagged(9, 0.5f - 0.5fi);
    printf("tagged: %d %a %a\n", t.tag, (double)__real__ t.z, (double)__imag__ t.z);

    dc (*fp)(dc) = dswap;
    show("fp", fp(3.0i));
    fc (*fq)(fc) = &fneg;
    f = (*fq)(1.0f);
    printf("fq: %a %a\n", (double)__real__ f, (double)__imag__ f);

    show("vsum", vsum(4, 1.0 + 1.0i, 2.0f + 2.0fi, 3.0 + 3.0i, (fc)4.0f));
    // through enough arguments that later ones spill to the stack
    show("vsum9", vsum(9, (dc)1, (fc)2, (dc)3, (fc)4, (dc)5, (fc)6, (dc)7, (fc)8,
                       (dc)9.0i));
    show("old", old_style(1.0f + 1.0fi, 2.0i, 0.5f));

    // a call's result is a value: its parts can be taken directly
    printf("parts: %a %a\n", __real__ dswap(5.0 - 6.0i), __imag__ dswap(5.0 - 6.0i));
    dc arr[2] = {dswap(1.0), fneg(2.0f)};
    show("arr0", arr[0]);
    show("arr1", arr[1]);
    return 0;
}
