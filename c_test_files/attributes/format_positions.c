// std: gnu17
#include <stdarg.h>
#include <stdio.h>

__attribute__((format(printf, 1, 0)))
static int print_list(const char *fmt, va_list args) {
    return vprintf(fmt, args);
}

static int print_number(int n, ...) {
    va_list args;
    va_start(args, n);
    int ret = print_list("%d\n", args);
    va_end(args);
    return ret;
}

int main(void) {
    if (printf("%2$*1$.*3$s %1$d\n", 4, "hello", 3) != 7) return 1;
    if (print_number(1, 7) != 2) return 2;
    if (0) printf("%99999999999999999999999999999999999d", 0);
    return 0;
}
