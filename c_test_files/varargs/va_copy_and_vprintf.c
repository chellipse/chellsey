/* `va_copy` (an independent cursor over the same arguments), a `va_list`
   handed to a helper by value (it decays to a pointer to its tag, so the
   helper advances the caller's list) and by pointer, and libc's
   vprintf/vsnprintf consuming our `va_list`. */

#define va_list __builtin_va_list
#define va_start __builtin_va_start
#define va_arg __builtin_va_arg
#define va_end __builtin_va_end
#define va_copy __builtin_va_copy

int printf(const char *fmt, ...);
int vprintf(const char *fmt, va_list ap);
int vsnprintf(char *buf, unsigned long n, const char *fmt, va_list ap);
int puts(const char *s);

int take_int(va_list ap) {
    return va_arg(ap, int);
}

double take_double(va_list *ap) {
    return va_arg(*ap, double);
}

/* each value is read twice: once through `ap`, once through a copy */
double copy_sum(int n, ...) {
    va_list ap, aq;
    va_start(ap, n);
    va_copy(aq, ap);
    double s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, double);
    for (int i = 0; i < n; i++)
        s += va_arg(aq, double) * 10;
    va_end(aq);
    va_end(ap);
    return s;
}

/* a copy taken midway continues from there */
int copy_midway(int n, ...) {
    va_list ap, aq;
    va_start(ap, n);
    int first = va_arg(ap, int);
    va_copy(aq, ap);
    int rest = 0;
    for (int i = 1; i < n; i++)
        rest += va_arg(ap, int);
    int again = 0;
    for (int i = 1; i < n; i++)
        again += va_arg(aq, int);
    va_end(aq);
    va_end(ap);
    return rest == again ? first + rest : -1;
}

/* helpers advance the caller's list in place */
double helpers(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int a = take_int(ap);
    double b = take_double(&ap);
    int c = take_int(ap);
    double d = take_double(&ap);
    va_end(ap);
    return a + b + c + d + n;
}

int my_printf(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int r = vprintf(fmt, ap);
    va_end(ap);
    return r;
}

int format(char *buf, unsigned long size, const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    int r = vsnprintf(buf, size, fmt, ap);
    va_end(ap);
    return r;
}

int main(void) {
    if (copy_sum(3, 1.0, 2.0, 3.0) != 66.0)
        return 1;
    if (copy_sum(10, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0) != 110.0)
        return 2;
    if (copy_midway(9, 100, 1, 2, 3, 4, 5, 6, 7, 8) != 136)
        return 3;
    if (helpers(4, 1, 0.5, 2, 0.25) != 7.75)
        return 4;

    const char *f = "%d %s %.3f %ld\n";
    char word[] = "va";
    if (my_printf(f, 7, word, 3.14159, -12345678901L) != 24)
        return 5;
    char buf[64];
    int w = format(buf, sizeof buf, f, 1, word, 0.5, 2L);
    if (w != 13)
        return 6;
    puts(buf);
    /* truncation reports the full length */
    if (format(buf, 4, f, 1, word, 0.5, 2L) != 13)
        return 7;
    puts(buf);
    return 0;
}
