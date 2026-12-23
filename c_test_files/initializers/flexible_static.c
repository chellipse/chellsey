// std: gnu17
#include <stdio.h>

/* A static object with a flexible array member may initialize the
   tail: gcc stores the values (the object grows past sizeof) while
   sizeof the type stays the fixed part. Automatic objects reject
   it (see errors/structs.c). */

struct W {
    int a;
    int s[];
};

static struct W gw = {1, {2, 3, 4}};
static struct W gw2 = {1, 2, 3};

int main(void) {
    printf("%d %d %d %d %d %zu\n", gw.a, gw.s[0], gw.s[2], gw2.a, gw2.s[1],
           sizeof(struct W));
    return 0;
}
