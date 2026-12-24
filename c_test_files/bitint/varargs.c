// flags: -std=c23
// _BitInt arguments are not promoted (6.5.2.2p6): va_arg reads each at its
// own type, narrow ones from a whole eightbyte, wide ones 8-byte aligned.
#include <stdarg.h>
#include <stdio.h>

static long sum(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    long r = 0;
    for (; *fmt; fmt++) {
        switch (*fmt) {
        case '4': r = r * 3 + va_arg(ap, _BitInt(4)); break;
        case '8': r = r * 3 + va_arg(ap, unsigned _BitInt(8)); break;
        case 'h': r = r * 3 + va_arg(ap, _BitInt(16)); break;
        case 'i': r = r * 3 + va_arg(ap, _BitInt(32)); break;
        case 'u': r = r * 3 + (long)va_arg(ap, unsigned _BitInt(37)); break;
        case 'w': r = r * 3 + (long)(va_arg(ap, unsigned _BitInt(70)) >> 40); break;
        case 'q': r = r * 3 + (long)(va_arg(ap, _BitInt(128)) >> 100); break;
        default: r = r * 3 + va_arg(ap, long); break;
        }
    }
    va_end(ap);
    return r;
}

int main(void) {
    printf("%ld\n", sum("48hiuwq", (_BitInt(4))-3, (unsigned _BitInt(8))200, (_BitInt(16))-30000,
                        (_BitInt(32))-2000000000, (unsigned _BitInt(37))0x1fffffffffuwb,
                        (unsigned _BitInt(70))0x3fffffffffffffffffuwb, -((_BitInt(128))1 << 110)));
    printf("%ld\n", sum("lllll4w4lq8h", 1L, 2L, 3L, 4L, 5L, (_BitInt(4))7,
                        (unsigned _BitInt(70))1 << 69, (_BitInt(4))-8, 6L,
                        (_BitInt(128))5 << 100, (unsigned _BitInt(8))1, (_BitInt(16))-1));
    return 0;
}
