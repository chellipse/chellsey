// std: gnu17
#include <stdio.h>

/* Variably-modified types in unevaluated contexts: a VLA type name
   compares compatible with the corresponding fixed array type, a
   conditional of array pointers keeps the constant bound, and
   qualifiers transmit to the elements. */

static void vla_compat(int n, int (*pai)[n], const int (*pcai)[n], int (*pa4i)[4]) {
    _Static_assert(__builtin_types_compatible_p(int[n], int[4]),
                   "variable and fixed bounds are compatible");
    _Static_assert(__builtin_types_compatible_p(typeof(n ? pcai : pai), typeof(pcai)),
                   "conditional transmits const to VLA elements");
    _Static_assert(sizeof *(n ? pa4i : pai) == 4 * sizeof(int),
                   "conditional retains the known constant bound");
    printf("checked\n");
}

int main(void) {
    int a4[4] = {1, 2, 3, 4};
    int an[2] = {5, 6};
    vla_compat(2, &an, &an, &a4);
    return 0;
}
