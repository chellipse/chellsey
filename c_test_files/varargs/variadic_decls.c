/* Variadic prototypes and definitions that never touch their variadic
   arguments: the fixed parameters still arrive normally, redeclarations must
   agree on `...`, and C23 allows `...` with no named parameter. */

int first(int a, ...);
int first(int a, ...);

int first(int a, ...) {
    return a * 2;
}

double fixed_mix(double x, int n, ...) {
    return x * n;
}

/* C23 6.7.6.3: `...` alone */
int none(...) {
    return 7;
}

int many_fixed(int a, int b, int c, int d, int e, int f, int g, ...) {
    return a + b + c + d + e + f + g;
}

int main(void) {
    if (first(21) != 42)
        return 1;
    if (first(5, 1, 2.0, (void *)0) != 10)
        return 2;
    if (fixed_mix(1.5, 4, 3.0, 4.0f, 'c') != 6.0)
        return 3;
    if (none() != 7 || none(1, 2, 3) != 7)
        return 4;
    if (many_fixed(1, 2, 3, 4, 5, 6, 7, 8, 9.0) != 28)
        return 5;
    return 0;
}
