#include <stdio.h>
#include <string.h>

#if __USE_FORTIFY_LEVEL != 2
#error expected glibc fortify level 2
#endif

int format(const char *src, size_t n)
{
    char buf[8];
    return snprintf(buf, n, "%s", src);
}

int copy_str(const char *src)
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
