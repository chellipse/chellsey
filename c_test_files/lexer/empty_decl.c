// std: gnu17
#include <stdio.h>

;
int x = 1;
;
#define NOOP_INIT /* no-op */
NOOP_INIT;
int main(void) {
    ;
    printf("%d\n", x);
    return 0;
}
;
