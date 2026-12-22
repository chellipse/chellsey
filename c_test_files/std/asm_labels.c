// GNU asm labels rename the symbol a declaration links under (the
// mechanism behind glibc's __REDIRECT declarations): the declared name
// stays callable, the definition goes by the label.
#include <stdio.h>

extern int f(void) __asm__("g");
extern int x __asm__("y");
extern int f_nul(void) __asm__("g\0ignored");
int nul_def __asm__("real_sym\0extra") = 7;
extern int real_sym;

int g(void) {
    return 5;
}
int y = 3;

static int block_scope(void) {
    extern int bf(void) __asm__("g");
    extern int bx __asm__("y");
    if (bf() != 5) return 1;
    if (bx != 3) return 2;
    return 0;
}

int main(void) {
    printf("%d %d %d %d %d\n", f(), x, f_nul(), nul_def, real_sym);
    if (f() != 5) return 1;
    if (x != 3) return 2;
    if (f_nul() != 5) return 4;
    if (nul_def != 7 || real_sym != 7) return 5;
    if (block_scope() != 0) return 3;
    return 0;
}
