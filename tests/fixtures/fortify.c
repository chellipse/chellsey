// <stdio.h> is deliberately not included: its fortify wrappers are
// variadic (see below) and are checked eagerly when fortify is on.
#include <string.h>

#if __USE_FORTIFY_LEVEL != 2
#error expected glibc fortify level 2
#endif

// NOTE: variadic fortify wrappers (snprintf -> __snprintf_chk) route
// through __builtin_va_arg_pack at __GNUC__ >= 4.3, which chellsey
// does not implement yet; this probe covers the non-variadic wrappers
// until it lands.
int format(const char *src)
{
    char buf[8] = {0};
    strcpy(buf, src);
    return buf[0];
}

int copy(const char *src, size_t n)
{
    char buf[8] = {0};
    memcpy(buf, src, n);
    return buf[0];
}
