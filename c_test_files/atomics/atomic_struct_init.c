// Complete `_Atomic` records with braced and designated initializers at
// file scope and block scope (automatic and static).
#include <stdatomic.h>
#include <stdio.h>

struct Pair4 {
    int a;
    int b;
};

struct Big {
    long x;
    long y;
    long z;
};

union Word {
    int i;
    unsigned int u;
};

_Atomic struct Pair4 ap4 = { 11, 22 };
_Atomic struct Pair4 ap4_desig = { .b = 44, .a = 33 };
_Atomic struct Big abig = { 100, 200, 300 };
_Atomic union Word aword = { .i = 77 };

int main(void) {
    struct Pair4 v1 = ap4;
    struct Pair4 v2 = atomic_load(&ap4_desig);
    struct Big vb = abig;
    union Word vw = aword;

    _Atomic struct Pair4 local = { 55, 66 };
    static _Atomic struct Pair4 slocal = { 77, 88 };
    struct Pair4 vl = local;
    struct Pair4 vs = slocal;

    struct Pair4 next = { 99, 111 };
    ap4 = next;
    struct Pair4 v3 = atomic_load(&ap4);

    printf("%d %d | %d %d | %ld %ld %ld | %d | %d %d | %d %d | %d %d\n",
           v1.a, v1.b, v2.a, v2.b, vb.x, vb.y, vb.z, vw.i,
           vl.a, vl.b, vs.a, vs.b, v3.a, v3.b);
    return 0;
}
