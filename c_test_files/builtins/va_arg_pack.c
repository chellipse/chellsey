// std: gnu17
#include <stdarg.h>
#include <stdio.h>

struct pair { int x, y; };

static void consume(int count, ...)
{
    va_list ap;
    va_start(ap, count);
    printf("%d", count);
    if (count) {
        int i = va_arg(ap, int);
        double d = va_arg(ap, double);
        struct pair pair = va_arg(ap, struct pair);
        const char *s = va_arg(ap, const char *);
        printf(": %d %.1f %d %d %s", i, d, pair.x, pair.y, s);
    }
    puts("");
    va_end(ap);
}

static inline __attribute__((always_inline))
void forward(int ignored, ...)
{
    consume(__builtin_va_arg_pack_len(), __builtin_va_arg_pack());
}

static inline __attribute__((always_inline))
void nested(int ignored, ...)
{
    forward(0, __builtin_va_arg_pack());
}

int main(void)
{
    struct pair pair = { 13, 17 };
    int n = 2;
    forward(0);
    nested(0, n++, 1.5f, pair, (const char *)"forwarded");
    printf("%d\n", n);
    return 0;
}
