/* Variadic functions meet other frame and expression features: an
   over-aligned local forces `rsp` realignment beside the register save
   area, and va_arg appears inside GNU statement expressions and as the
   controlling expression of _Generic. */

#define va_list __builtin_va_list
#define va_start __builtin_va_start
#define va_arg __builtin_va_arg
#define va_end __builtin_va_end

int printf(const char *fmt, ...);

struct dd { double x, y; };

/* alignas(64) local plus every register class read back, and the stack */
double aligned_sum(int n, ...) {
    alignas(64) double buf[8];
    va_list ap;
    va_start(ap, n);
    double s = 0;
    for (int i = 0; i < n; i++) {
        buf[i % 8] = va_arg(ap, double) + va_arg(ap, int);
        s += buf[i % 8];
    }
    struct dd last = va_arg(ap, struct dd);
    va_end(ap);
    /* the realigned local really is 64-byte aligned */
    if ((unsigned long)buf % 64 != 0)
        return -1;
    return s + last.x - last.y;
}

/* the va_list itself sits next to a 32-byte-aligned local; more variadic
   longs than registers, so the overflow area is read too */
long aligned_longs(int n, ...) {
    va_list ap;
    alignas(32) long v[4] = { 0, 0, 0, 0 };
    va_start(ap, n);
    for (int i = 0; i < n; i++)
        v[i % 4] += va_arg(ap, long);
    va_end(ap);
    if ((unsigned long)v % 32 != 0)
        return -1;
    return v[0] * 1000 + v[1] * 100 + v[2] * 10 + v[3];
}

int stmt_exprs(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int total = 0;
    for (int i = 0; i < n; i++)
        total += ({
            int v = va_arg(ap, int);
            v < 0 ? -v : v;
        });
    struct dd d = ({ va_arg(ap, struct dd); });
    va_end(ap);
    return total + (int)(d.x * d.y);
}

#define kind(x) _Generic((x), int: 1, long: 2, double: 3, default: 0)

int generic(int n, ...) {
    va_list ap;
    va_start(ap, n);
    /* _Generic's controlling expression is not evaluated: nothing is
       consumed here, so the reads below see the first arguments */
    int k = kind(va_arg(ap, int)) * 100 + kind(va_arg(ap, long)) * 10
            + kind(va_arg(ap, double));
    int a = va_arg(ap, int);
    long b = va_arg(ap, long);
    double c = _Generic(va_arg(ap, double), double: va_arg(ap, double), default: 0.0);
    va_end(ap);
    return k * 10000 + a * 1000 + (int)b * 100 + (int)c + n;
}

int main(void) {
    struct dd d = { 7.5, 0.5 };
    printf("%g\n", aligned_sum(10, 0.5, 1, 1.5, 2, 2.5, 3, 3.5, 4, 4.5, 5, 5.5, 6, 6.5, 7, 7.5,
                               8, 8.5, 9, 9.5, 10, d));
    printf("%ld\n", aligned_longs(9, 1L, 2L, 3L, 4L, 5L, 6L, 7L, 8L, 9L));
    struct dd e = { 2.0, 3.5 };
    printf("%d\n", stmt_exprs(8, 1, -2, 3, -4, 5, -6, 7, -8, e));
    printf("%d\n", generic(4, 5, 6L, 70.0));
    return 0;
}
