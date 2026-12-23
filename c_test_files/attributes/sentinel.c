#include <stdarg.h>

static int first(int fixed, ...) __attribute__((sentinel(1)));

static int first(int fixed, ...) {
    va_list args;
    va_start(args, fixed);
    void *end = va_arg(args, void *);
    int result = va_arg(args, int);
    va_end(args);
    return end == (void *)0 ? result : fixed;
}

int main(void) {
    return first(1, (void *)(1 - 1), 0);
}
