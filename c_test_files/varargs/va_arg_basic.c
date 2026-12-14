/* Defining variadic functions: `__builtin_va_list` and the
   `__builtin_va_start`/`va_arg`/`va_end` builtins behind <stdarg.h>, reading
   int, unsigned, long, pointer and double arguments from the register save
   area and, past six integer / eight floating registers, the overflow area. */

#define va_list __builtin_va_list
#define va_start __builtin_va_start
#define va_arg __builtin_va_arg
#define va_end __builtin_va_end

long sum_ints(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}

double sum_doubles(int n, ...) {
    va_list ap;
    va_start(ap, n);
    double s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, double);
    va_end(ap);
    return s;
}

/* `kinds` encodes each argument's type: i int, u unsigned, l long, d double,
   p pointer to int (its pointee is summed) */
double sum_mixed(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = 0;
    for (int i = 0; kinds[i]; i++) {
        if (kinds[i] == 'i')
            s += va_arg(ap, int);
        else if (kinds[i] == 'u')
            s += va_arg(ap, unsigned);
        else if (kinds[i] == 'l')
            s += va_arg(ap, long);
        else if (kinds[i] == 'd')
            s += va_arg(ap, double);
        else
            s += *va_arg(ap, int *);
    }
    va_end(ap);
    return s;
}

/* Named parameters already on the stack: the overflow area starts after
   them, and the named doubles use up xmm registers first. */
long after_stack_named(long a, long b, long c, long d, long e, long f, long g, double x, ...) {
    va_list ap;
    va_start(ap, x);
    long s = a + b + c + d + e + f + g + (long)x;
    s += va_arg(ap, long) * 1000;
    s += (long)va_arg(ap, double) * 100000;
    s += va_arg(ap, long) * 10000000;
    va_end(ap);
    return s;
}

/* signedness survives the trip: negative ints sign-extend, large unsigned
   values zero-extend */
long extremes(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long a = va_arg(ap, int);
    unsigned long b = va_arg(ap, unsigned);
    long c = va_arg(ap, long);
    unsigned long long d = va_arg(ap, unsigned long long);
    va_end(ap);
    if (a != -5 || b != 4294967295ul || c != -9000000000l || d != 18446744073709551615ull)
        return 1;
    return n;
}

/* restarting: va_start again after va_end */
int twice(int n, ...) {
    va_list ap;
    int first = 0, again = 0;
    va_start(ap, n);
    for (int i = 0; i < n; i++)
        first += va_arg(ap, int);
    va_end(ap);
    va_start(ap, n);
    for (int i = 0; i < n; i++)
        again += va_arg(ap, int) * 2;
    va_end(ap);
    return again - first;
}

int main(void) {
    if (sum_ints(0) != 0)
        return 1;
    if (sum_ints(3, 1, 2, 3) != 6)
        return 2;
    if (sum_ints(12, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12) != 78)
        return 3;
    if (sum_doubles(3, 0.5, 1.5, 2.25) != 4.25)
        return 4;
    if (sum_doubles(11, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0) != 66.0)
        return 5;
    /* float and char arguments arrive promoted */
    if (sum_doubles(2, 1.5f, 2.5f) != 4.0)
        return 6;
    if (sum_ints(2, 'a', (short)-2) != 95)
        return 7;

    int x = 40;
    double m = sum_mixed("idlpudididid" "i", 1, 0.5, 100000000000L, &x, 3u, 0.25, -7, 1.0, 8,
                         2.0, 9, 4.0, 10);
    if (m != 100000000000.0 + 1 + 0.5 + 40 + 3 + 0.25 - 7 + 1.0 + 8 + 2.0 + 9 + 4.0 + 10)
        return 8;

    if (after_stack_named(1, 2, 3, 4, 5, 6, 7, 8.0, 9L, 3.0, 4L) != 36 + 9000 + 300000 + 40000000)
        return 9;
    if (extremes(77, -5, 4294967295u, -9000000000l, 18446744073709551615ull) != 77)
        return 10;
    if (twice(4, 1, 2, 3, 4) != 10)
        return 11;
    return 0;
}
