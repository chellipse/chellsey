// std: c11
// ISO C11/C17 with variable length arrays: the optional feature is present
// (no `__STDC_NO_VLA__`, 6.10.9.3), so a strict-mode program may use VLAs,
// VLA parameters and run-time `sizeof` -- here a matrix product whose
// dimensions are read at run time.
int printf(const char *, ...);

#ifdef __STDC_NO_VLA__
#error "variable length arrays are implemented"
#endif

static void multiply(int n, int k, int m, const long a[n][k], const long b[k][m], long c[n][m]) {
    for (int i = 0; i < n; i++)
        for (int j = 0; j < m; j++) {
            long s = 0;
            for (int t = 0; t < k; t++)
                s += a[i][t] * b[t][j];
            c[i][j] = s;
        }
}

static long trace_power(int n, int power) {
    long a[n][n], r[n][n];
    for (int i = 0; i < n; i++)
        for (int j = 0; j < n; j++) {
            a[i][j] = (i + 2 * j) % 5 - 1;
            r[i][j] = i == j;
        }
    for (int p = 0; p < power; p++) {
        long t[n][n];
        multiply(n, n, n, (const long (*)[n])r, (const long (*)[n])a, t);
        for (int i = 0; i < n; i++)
            for (int j = 0; j < n; j++)
                r[i][j] = t[i][j];
    }
    long tr = 0;
    for (int i = 0; i < n; i++)
        tr += r[i][i];
    return tr;
}

int main(void) {
    for (int n = 1; n <= 6; n++) {
        long rows[n];
        printf("n=%d bytes=%d trace=%ld\n", n, (int)(sizeof rows * n), trace_power(n, 4));
    }
    return 0;
}
