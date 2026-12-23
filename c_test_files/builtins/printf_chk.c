// std: gnu17

#include <stdarg.h>
#include <stdio.h>

static int check(const char *format, ...) {
    va_list ap, copy;
    va_start(ap, format);
    va_copy(copy, ap);
    int a = __builtin___vprintf_chk(1, format, ap);
    int b = __builtin___vfprintf_chk(stdout, 1, format, copy);
    va_end(copy);
    va_end(ap);
    return a != 3 || b != 3;
}

int main(void) {
    int flag = 0;
    int a = __builtin___printf_chk(flag++, "%d\n", 12);
    int b = __builtin___fprintf_chk(stdout, flag++, "%d\n", 34);
    return flag != 2 || a != 3 || b != 3 || check("%d\n", 56);
}
