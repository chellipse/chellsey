// std: gnu17
#include <stdio.h>
#include <stddef.h>

/* A struct with a flexible array member may not, in ISO C, be a member
   of a struct or an element of an array (6.7.2.1p18 in C23 numbering),
   but gcc accepts both as an extension, sized by the fixed part; as a
   union member it does not even merit a pedantic warning. Only the
   fixed parts are touched here (plus the union's trailing storage,
   which the union's own size provides), so nothing goes out of bounds. */

struct Inner {
    int n;
    int a[];
};

union U {
    struct Inner in;
    unsigned char buf[64];
};

struct Outer {
    int tag;
    struct Inner in;
};

struct Outer2 {
    struct Inner in;
    int x;
};

int main(void) {
    struct Inner arr[2];
    arr[0].n = 10;
    arr[1].n = 20;

    union U u;
    u.in.n = 3;
    u.in.a[0] = 42;
    u.in.a[5] = 9;

    struct Outer o;
    o.tag = 1;
    o.in.n = 4;

    struct Outer2 o2;
    o2.in.n = 5;
    o2.x = 6;

    printf("%zu %zu %zu %zu %zu\n", sizeof(struct Inner),
           sizeof(struct Outer), sizeof(struct Outer2), sizeof(union U),
           sizeof(arr));
    printf("%d %d %d %d %d %d %d %d\n", arr[0].n, arr[1].n, u.in.n,
           u.in.a[0], u.in.a[5], o.tag, o.in.n, o2.in.n);
    printf("%d\n", o2.x);
    return 0;
}
