// std: gnu23
// _Complex __int128 / unsigned _Complex __int128: negation, conjugate,
// subtraction from a real, and Smith-algorithm division (both branches,
// signed and unsigned parts, and a real dividend).
#include <stdint.h>
#include <stdio.h>

static void p128(const char *tag, unsigned __int128 v) {
    printf("%s=%016llx%016llx\n", tag,
           (unsigned long long)(v >> 64), (unsigned long long)v);
}

static void show(const char *tag, _Complex __int128 z) {
    printf("%s=", tag);
    p128("r", (unsigned __int128)__real__ z);
    p128(" i", (unsigned __int128)__imag__ z);
}

int main(void) {
    _Complex __int128 a = 3 + 4i;
    _Complex __int128 b = 1 + 2i;
    _Complex __int128 neg = -a;
    show("neg", neg);
    _Complex __int128 conj = __builtin_conj(a);
    show("conj", conj);
    _Complex __int128 sub = 10 - a;
    show("rsub", sub);
    _Complex __int128 msub = a - b;
    show("sub", msub);

    // |c| < |d| branch and |c| >= |d| branch of the division algorithm
    show("div1", a / b);
    show("div2", b / a);
    _Complex __int128 c = -100 + 7i;
    _Complex __int128 d = 3 - 5i;
    show("div3", c / d);
    show("div4", d / c);
    // a real dividend has a zero imaginary part
    show("divr", 100 / b);
    show("divr2", -7 / a);

    // runtime (non-constant) parts, including a large component
    volatile _Complex __int128 va = a;
    volatile __int128 vh = (__int128)1 << 100;
    _Complex __int128 big = vh + 3i;
    _Complex __int128 bigq = big / va;
    show("bigdiv", bigq);
    _Complex __int128 bigneg = -big;
    show("bigneg", bigneg);

    // unsigned parts: division compares the parts directly
    unsigned _Complex __int128 ua = 7 + 4i;
    unsigned _Complex __int128 ub = 2 + 1i;
    unsigned _Complex __int128 uq = ua / ub;
    printf("udiv=%llx,%llx uneg=", (unsigned long long)__real__ uq,
           (unsigned long long)__imag__ uq);
    p128("r", (unsigned __int128)__real__(-(ua / 1)));
    return 0;
}
