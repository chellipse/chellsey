// std: gnu17
// GNU zero-length arrays (also in -std=c23 mode they are constraint
// violations, so this file is gnu17): size 0 with the element alignment,
// usable as a struct tail indexed past like a flexible array member.

#include <stddef.h>
#include <stdlib.h>

struct S {
    char c;
    int a[0];
};
struct Only {
    int a[0];
};
union U {
    int a[0];
    char c;
};
typedef int A0[0];

int z[0] = {};
static int sz[0];

int f(int a[0]) { return a[3]; }

int main(void) {
    if (sizeof(int[0]) != 0) return 1;
    if (_Alignof(int[0]) != _Alignof(int)) return 2;
    if (sizeof(struct S) != 4) return 3;
    if (offsetof(struct S, a) != 4) return 4;
    if (sizeof(struct Only) != 0) return 5;
    if (sizeof(union U) != 4) return 6;
    if (sizeof(A0) != 0 || sizeof z != 0 || sizeof sz != 0) return 7;

    int local[0];
    if (sizeof local != 0) return 8;
    (void)&local;

    struct S s = {1, {}};
    if (s.c != 1) return 9;

    struct S *p = malloc(sizeof *p + 4 * sizeof(int));
    if (!p) return 11;
    p->a[3] = 11;
    if (p->a[3] != 11 || f(p->a) != 11) return 12;
    free(p);

    int (*g(void))[0];
    if (sizeof *g() != 0) return 13;
    return 0;
}
