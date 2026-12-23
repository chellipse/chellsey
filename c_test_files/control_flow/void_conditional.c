// std: gnu17
#include <stdio.h>

/* One void arm makes the whole conditional void (gcc's extension):
   both arms are evaluated for their effects and the result is
   discarded — the dead-code idiom from tcc's tests2. */

static void vf(void) {
    printf("vf\n");
}

int main(void) {
    (1 ? printf("then\n") : ({ vf(); }));
    (0 ? printf("then\n") : ({ vf(); }));
    (1
         ? printf("timeout=%ld\n", 2L)
         : ({
               int i = 1;
               while (1)
                   while (i--)
                   label:
                       printf("error\n");
               goto label;
           }));
    printf("sz=%zu\n", sizeof(1 ? 7 : ((void)0)));
    return 0;
}
