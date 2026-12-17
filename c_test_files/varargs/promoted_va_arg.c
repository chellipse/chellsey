// std: c17
/* Unexecuted va_arg with promoted types compiles and preserves the requested type. */
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>

static int check_unexecuted(int flag, ...) {
    va_list ap;
    va_start(ap, flag);
    int r = 0;
    if (flag == 0) {
        r = va_arg(ap, int);
    } else if (flag == 1) {
        r = (int)va_arg(ap, char);
    } else if (flag == 2) {
        r = (int)va_arg(ap, signed char);
    } else if (flag == 3) {
        r = (int)va_arg(ap, unsigned char);
    } else if (flag == 4) {
        r = (int)va_arg(ap, short);
    } else if (flag == 5) {
        r = (int)va_arg(ap, unsigned short);
    } else if (flag == 6) {
        r = (int)va_arg(ap, _Bool);
    } else if (flag == 7) {
        r = (int)va_arg(ap, float);
    }
    int sizes = (int)sizeof(va_arg(ap, char))
        + (int)sizeof(va_arg(ap, short)) * 10
        + (int)sizeof(va_arg(ap, float)) * 100
        + (int)sizeof(va_arg(ap, _Bool)) * 1000;
    int generics = _Generic(va_arg(ap, char), char : 1, default : 0)
        + _Generic(va_arg(ap, short), short : 2, default : 0)
        + _Generic(va_arg(ap, float), float : 4, default : 0)
        + _Generic(va_arg(ap, _Bool), _Bool : 8, default : 0);
    va_end(ap);
    return r + sizes + generics;
}

int main(void) {
    printf("%d\n", check_unexecuted(0, 42));
    return 0;
}
