// std: gnu17
#include <stdio.h>

asm(".text");
asm("");
__asm__(".section .rodata\n.globl asm_const_val\n.p2align 2\nasm_const_val:\n.long 12345\n.text\n"
        ".globl asm_add_pair\n.type asm_add_pair, @function\nasm_add_pair:\n"
        "leal (%rdi, %rsi, 1), %eax\nret\n");

extern const int asm_const_val;
extern int asm_add_pair(int a, int b);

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
    printf("%d %d\n", asm_const_val, asm_add_pair(17, 25));
    return 0;
}
