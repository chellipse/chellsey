/* C23: `...` with no named parameter, and the one-argument `va_start(ap)`
   that gcc's <stdarg.h> maps to `__builtin_c23_va_start` (N3220 7.16.1.4). */
// std: c23

#define va_list __builtin_va_list
#define va_start(...) __builtin_c23_va_start(__VA_ARGS__)
#define va_arg __builtin_va_arg
#define va_end __builtin_va_end

/* the count comes first among the variadic arguments themselves */
int sum(...) {
    va_list ap;
    va_start(ap);
    int n = va_arg(ap, int);
    int s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}

/* the C23 form still accepts (and ignores) a second argument */
double scaled(double k, ...) {
    va_list ap;
    va_start(ap, k);
    double v = va_arg(ap, double);
    va_end(ap);
    return k * v;
}

int main(void) {
    if (sum(0) != 0)
        return 1;
    if (sum(3, 4, 5, 6) != 15)
        return 2;
    if (sum(8, 1, 2, 3, 4, 5, 6, 7, 8) != 36)
        return 3;
    if (scaled(2.0, 1.25) != 2.5)
        return 4;
    return 0;
}
