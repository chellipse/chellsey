// 32-bit base and index registers in inline asm memory operands, which
// gcc's `%N` substitution produces for int operands.
#include <stdio.h>

static int add_lea(int a, int b) {
    int r;
    __asm__("leal (%1,%2), %0" : "=r"(r) : "r"(a), "r"(b));
    return r;
}

static int scaled_lea(int a, int b) {
    int r;
    __asm__("leal 3(%1,%2,4), %0" : "=r"(r) : "r"(a), "r"(b));
    return r;
}

int main(void) {
    printf("%d\n", add_lea(40, 2));
    printf("%d\n", add_lea(-7, 3));
    printf("%d\n", scaled_lea(1, 10));
    printf("%d\n", scaled_lea(-100, -1));
    return 0;
}
