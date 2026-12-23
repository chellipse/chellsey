// std: gnu17
// The `__builtin___*_chk` family: lowers to the glibc `__*_chk` symbol
// (or the plain function when gcc folds the check away), with the
// object-size argument from `__builtin_object_size`.

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int via_vsnprintf(char *d, unsigned long n, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int r = __builtin___vsnprintf_chk(d, n, 0, __builtin_object_size(d, 1), fmt, ap);
    va_end(ap);
    return r;
}

int main(void) {
    char buf[32];
    char *hp = malloc(16);
    if (!hp) return 1;

    __builtin___memcpy_chk(buf, "abc", 3, __builtin_object_size(buf, 0));
    if (memcmp(buf, "abc", 3) != 0) return 2;
    __builtin___memcpy_chk(hp, "abcdefghij", 10, __builtin_object_size(hp, 0));
    if (memcmp(hp, "abcdefghij", 10) != 0) return 3;
    __builtin___memset_chk(buf, 'x', 4, __builtin_object_size(buf, 0));
    if (buf[0] != 'x' || buf[3] != 'x' || buf[1] != 'x') return 4;

    __builtin___strcpy_chk(buf, "hi", __builtin_object_size(buf, 0));
    if (strcmp(buf, "hi") != 0) return 5;
    char *e = __builtin___mempcpy_chk(buf, "zz", 2, __builtin_object_size(buf, 0));
    if (e != buf + 2) return 6;
    __builtin___strcat_chk(buf, "!", __builtin_object_size(buf, 0));
    if (strcmp(buf, "hi!") != 0) return 7;
    __builtin___strncpy_chk(buf, "hello", 3, __builtin_object_size(buf, 0));
    if (memcmp(buf, "hel", 3) != 0) return 8;
    __builtin___strncat_chk(buf, "p", 1, __builtin_object_size(buf, 0));
    if (buf[3] != 'p') return 9;

    int r = __builtin___snprintf_chk(buf, sizeof buf, 0,
                                     __builtin_object_size(buf, 0), "%s-%d", "q", 7);
    if (r != 4 || strcmp(buf, "q-7") != 0) return 10;
    r = __builtin___sprintf_chk(buf, 0, __builtin_object_size(buf, 0), "%c%c", 'A', 'B');
    if (r != 2 || strcmp(buf, "AB") != 0) return 11;
    r = via_vsnprintf(buf, sizeof buf, "%d", 42);
    if (r != 2 || strcmp(buf, "42") != 0) return 12;

    free(hp);
    return 0;
}
