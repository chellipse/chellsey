// std: gnu17
#include <stdio.h>

/* Conditional pointer arms (6.5.15p6): with a `void *` on one side the
   result is `void *` with the pointees' qualifiers united — even when
   one arm is a null pointer constant — and only otherwise does a null
   pointer constant take the other arm's type. */

int main(void) {
    int fails = 0;
    if (_Generic(0 ? (int volatile *)0 : (void const *)0,
                 void const volatile *: 1, default: 2) != 1) fails += 1;
    if (_Generic(0 ? (int volatile *)0 : (void const *)1,
                 void const volatile *: 1, default: 2) != 1) fails += 2;
    if (_Generic(0 ? (void const *)0 : (int volatile *)0,
                 void const volatile *: 1, default: 2) != 1) fails += 4;
    if (_Generic(0 ? (long *)0 : 0, long *: 1, default: 2) != 1) fails += 8;
    if (_Generic(0 ? 0 : (long *)0, long *: 1, default: 2) != 1) fails += 16;
    // an unqualified null `void *` arm loses to the other arm's type
    if (_Generic(0 ? (long *)0 : (void *)0, long *: 1, default: 2) != 1) fails += 32;
    if (_Generic(0 ? (void *)0 : (long *)0, long *: 1, default: 2) != 1) fails += 64;
    if (_Generic(0 ? (int const *)0 : (void *)0, int const *: 1, default: 2) != 1) fails += 128;
    printf("%d\n", fails);
    return fails;
}
