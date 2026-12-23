// std: gnu17
#include <stdio.h>

asm(".text");
asm("");

static void barriers(void) {
    asm("nop");
    asm volatile("nop; pause");
    __asm__ __volatile__("mfence\n\tlfence\n\tsfence");
    asm inline("nop");
    asm inline volatile("cld; clc; stc; cmc");
}

int main(void) {
    barriers();
    asm("/* comment */\n"
        "nop # trailing comment\n"
        "nop");
    printf("ok\n");
    return 0;
}
