// std: gnu17
// flags: -O2 -D_FORTIFY_SOURCE=3
#include <stdio.h>
#include <string.h>

#if defined _FORTIFY_SOURCE && __USE_FORTIFY_LEVEL != 3
#error expected glibc fortify level 3
#endif

static inline __attribute__((always_inline))
size_t available(const void *p)
{
    return __builtin_dynamic_object_size(p, 0);
}

int main(int argc, char **argv)
{
    (void)argv;
    size_t n = 16u + (unsigned)argc % 16u;
    char buf[n];
    size_t start = (unsigned)argc % 4u;
    size_t space = available(buf + start);
    int len = snprintf(buf + start, n - start, "%s %d", "fortify", 3);
    char copy[16];
    memcpy(copy, buf + start, (size_t)len + 1);
    printf("%s: %zu %zu\n", copy, space, available(buf + n));
    return 0;
}
