// std: gnu17
#include <stdio.h>

/* A brace-elided string literal initializes the first character-array
   subobject reachable through first members (6.7.10p21 elision). */

typedef unsigned char u8;

struct T {
    u8 s[16];
    u8 a;
};

struct U {
    u8 a;
    struct T t;
    u8 b;
};

static struct U u1 = {3, "huhu", 43, 9};
static struct U u2 = {3, {"huhu", 43}, 9};

int main(void) {
    struct U lu = {3, "huhu", 43, 9};
    printf("%d %d %d %d %d %d %d %d\n", u1.a, u1.t.s[0], u1.t.a, u1.b, u2.t.s[1],
           u2.b, lu.t.s[2], lu.b);
    return 0;
}
