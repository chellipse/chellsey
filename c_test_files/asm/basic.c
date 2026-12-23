// std: gnu17
#include <stdio.h>

asm(".text");
asm("");
__asm__(".section .rodata\n.globl asm_const_val\n.p2align 2\nasm_const_val:\n.long 12345\n.text");

extern const int asm_const_val;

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
        ".byte 0x90\n"
        ".p2align 2\n"
        "nop");
    printf("%d\n", asm_const_val);
    return 0;
}
