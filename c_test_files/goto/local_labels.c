// std: gnu17
// GNU local labels: `__label__` at a block's head scopes the label to
// that block, so sibling blocks may reuse the name, a local label may
// shadow a function label, and gotos from nested blocks (including
// statement expressions in macros) can target it.

#define L(x) ({ __label__ a; goto a; a: x; })

static int f(void) {
    { __label__ a; goto a; a:; }
    { __label__ a; goto a; a:; }
    return 3;
}

static int shadow(void) {
    goto a;
    { __label__ a; goto a; a:; }
a:
    return 4;
}

static int outer(void) {
    __label__ a;
    { goto a; }
a:
    return 5;
}

int main(void) {
    if (f() != 3) return 1;
    if (shadow() != 4) return 2;
    if (outer() != 5) return 3;
    if (L(6) != 6) return 4;
    {
        __label__ a, b;
        goto b;
        a:
        return 7;
        b:
        goto a;
    }
}
