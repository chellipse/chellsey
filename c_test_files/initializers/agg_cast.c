// std: gnu17
#include <stdio.h>

/* A cast to a record type (gcc extension): a compatible aggregate
   operand passes through, so `(struct S)src` initializes a member. */

struct S {
    int a;
    int b;
};

struct V {
    struct S s;
    int z;
};

int main(void) {
    struct S src = {7, 8};
    struct V v1 = {(struct S)src, 9};
    struct V v2 = {src, 10};
    struct S c = (struct S)src;
    printf("%d %d %d %d %d %d %d\n", v1.s.a, v1.s.b, v1.z, v2.s.b, v2.z, c.a, c.b);
    return 0;
}
