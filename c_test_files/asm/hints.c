// std: gnu17
#include <stdio.h>

/* Operand-free and empty-template asm used as a hint or barrier, as real
   projects write it: zstd's `.p2align` and empty ordering barriers,
   xxhash's empty-template compiler guard, QuickJS's `pause`. Operand
   expressions are still evaluated for their side effects. */

static int counter;
static int bump(void) {
    counter += 1;
    return counter;
}

static int guarded(int x) {
    __asm__("" : "+r"(x));
    return x + 1;
}

int main(void) {
    int n = 5;
    asm volatile("nop");
    __asm__ volatile("nop");
    __asm__ volatile("pause" ::: "memory");
    __asm__(".p2align 5");
    __asm__("");
    __asm__("" :: "r"(bump()));
    printf("%d %d %d\n", n, counter, guarded(41));
    return 0;
}
