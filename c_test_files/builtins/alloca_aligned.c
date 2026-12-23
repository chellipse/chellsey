// std: gnu17

#include <stdint.h>

#if !__has_builtin(__builtin_alloca_with_align) || !__has_builtin(__builtin_alloca_with_align_and_max)
#error missing aligned alloca builtins
#endif

static int checked(unsigned size) {
    unsigned char *a = __builtin_alloca_with_align(size++, 8 * _Alignof(long double));
    unsigned char *b = __builtin_alloca_with_align_and_max(size++, 65536.0, 64.0);
    unsigned char *c = __builtin_alloca(8.0);
    if ((uintptr_t)a % _Alignof(long double) || (uintptr_t)b % 8192) return 1;
    a[0] = 7;
    b[0] = 9;
    c[7] = 13;
    return size != 19 || a[0] + b[0] + c[7] != 29;
}

int main(void) {
    volatile unsigned size = 17;
    return checked(size);
}
