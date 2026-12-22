/* GNU `visibility` attribute and `#pragma GCC visibility push/pop`
   (ELF st_other, direct RIP-relative addressing, and `-rdynamic` dlsym
   behaviour are verified in tests/elf_object.rs). */
#include <stdio.h>

int v_default __attribute__((visibility("default"))) = 1;
int v_hidden __attribute__((visibility("hidden"))) = 2;
int v_protected __attribute__((visibility("protected"))) = 3;
int v_internal __attribute__((visibility("internal"))) = 4;

__attribute__((visibility("hidden")))
int f_hidden(int x) { return x + v_hidden; }

__attribute__((visibility("protected")))
int f_protected(int x) { return x + v_protected; }

__attribute__((visibility("internal")))
int f_internal(int x) { return x + v_internal; }

#pragma GCC visibility push(hidden)
int p_hidden = 10;
int p_explicit __attribute__((visibility("default"))) = 20;
int p_fn(void) { return p_hidden + p_explicit; }
#pragma GCC visibility pop

int main(void) {
    int (*fp)(int) = f_hidden;
    int *vp = &v_hidden;
    printf("%d %d %d %d %d %d\n",
           v_default, *vp, fp(5), f_protected(6), f_internal(7), p_fn());
    return 0;
}
