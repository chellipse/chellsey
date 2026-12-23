// std: gnu17
#include <stdio.h>

static int calls;
static int object = 11;
static int *address = &object ?: (int *)0;
static double floating = 0.0 ?: 2.5;
static double _Complex constant = 2.0i ?: 3.0i;
enum { CHOSEN = 6 ?: 4, FALLBACK = 0 ?: 4 };

static int next(int value) {
    ++calls;
    return value;
}

static double _Complex complex_next(void) {
    ++calls;
    return 2.0i;
}

int main(void) {
    int a = next(7) ?: next(9);
    int b = next(0) ?: next(8);
    int n = 0;
    int c = n++ ?: ++n;
    int d = n++ ?: ++n;
    int e = 0 ?: 0 ?: 5;
    printf("%d %d %d %d %d %d %d\n", a, b, c, d, e, n, calls);

    const int *p = 0;
    int *q = &object;
    _Static_assert(__builtin_types_compatible_p(typeof(p ?: q), const int *), "composite pointer");
    _Static_assert(__builtin_types_compatible_p(typeof(0 ?: q), int *), "null pointer");
    _Static_assert(__builtin_types_compatible_p(typeof((short)1 ?: (short)2), int), "promotion");
    _Static_assert(__builtin_types_compatible_p(typeof(1U ?: -1L), long), "usual conversions");
    _Static_assert(__builtin_types_compatible_p(typeof(1.0f ?: 1.0), double), "float conversion");
    printf("%d %d %d %g %d %d\n", *(p ?: q), *(0 ?: q), *address, floating, CHOSEN, FALLBACK);

    double _Complex z = complex_next() ?: 3;
    next(1) ?: (void)next(10);
    next(0) ?: (void)next(10);
    printf("%g %g %g %d\n", __real__ z, __imag__ z, __imag__ constant, calls);
    return 0;
}
