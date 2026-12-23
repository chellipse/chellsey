// std: gnu17
#include <stdio.h>

/* An unsized array completed by `{}` has length zero (GNU
   extension): sizeof is 0 at file scope, block scope, and in a
   compound literal. */

static int sarr[] = {};
int garr[] = {};

int main(void) {
    int larr[] = {};
    static int sloc[] = {};
    int *p = (int []){};
    printf("%zu %zu %zu %zu %zu %zu\n", sizeof(sarr), sizeof(garr), sizeof(larr),
           sizeof(sloc), sizeof(*p), sizeof((int[]){}));
    return 0;
}
