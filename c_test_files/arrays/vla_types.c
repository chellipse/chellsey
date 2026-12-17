/* Variably modified types beyond the object itself: `sizeof` of a VLA, of
   a VLA type name and of a VLA-typed expression, computed at run time
   (the latter two evaluating their bound and operand); pointers to VLAs
   stepped, subtracted and subscripted (`a[i][j]` on `int a[n][m]`, three
   dimensions, a fixed dimension around a variable one); VLA parameters,
   their bounds taken from earlier parameters on entry, including `[*]` in
   a prototype; and casts to pointer-to-VLA types. */
int printf(const char *, ...);

static long weighted(int n, int m, int a[n][m]) {
    long s = 0;
    for (int i = 0; i < n; i++)
        for (int j = 0; j < m; j++)
            s += a[i][j] * (i + 1);
    return s * 100 + (long)(sizeof a[0] + sizeof *a);
}

static void fill(int n, int m, double (*p)[m]) {
    for (int i = 0; i < n; i++)
        for (int j = 0; j < m; j++)
            p[i][j] = i * 10 + j;
}

static long static_param(int n, int a[static n], int k) {
    long s = 0;
    for (int i = 0; i < n; i++)
        s += a[i] * k;
    return s;
}

void corner(int n, int a[*][*]);

void corner(int n, int a[n][n]) {
    a[n - 1][n - 1] = n * 100;
}

static long cube(int x, int y, int z) {
    int c[x][y][z];
    for (int i = 0; i < x; i++)
        for (int j = 0; j < y; j++)
            for (int k = 0; k < z; k++)
                c[i][j][k] = i * 100 + j * 10 + k;
    long sizes = (long)(sizeof c * 10000 + sizeof c[0] * 100 + sizeof c[0][0]);
    return sizes + c[x - 1][y - 1][z - 1] + c[1][0][1];
}

static long mixed(int m) {
    short rows[3][m];
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < m; j++)
            rows[i][j] = (short)(i - j);
    short (*r)[m] = rows;
    return (long)sizeof rows * 1000 + r[2][m - 1] + (long)sizeof r[1];
}

int main(void) {
    int n = 4, m = 5;
    int a[n][m];
    for (int i = 0; i < n; i++)
        for (int j = 0; j < m; j++)
            a[i][j] = i * m + j;
    printf("sizeof %d %d %d %d\n", (int)sizeof a, (int)sizeof a[0], (int)sizeof(int[n][m]),
           (int)sizeof(double[m]));
    printf("weighted %ld\n", weighted(n, m, a));

    double d[3][m];
    fill(3, m, d);
    printf("fill %g %g\n", d[2][4], d[1][3]);

    int (*p)[m] = a;
    p++;
    int first = (*p)[2];
    long diff = p - a;
    p += 2;
    printf("ptr %d %ld %d %d\n", first, diff, p[0][1], *(*(a + 3) + 4));
    p--;
    printf("ptr back %d %ld\n", p[0][0], (long)(a + n - p));

    int b[n][n];
    corner(n, b);
    printf("corner %d\n", b[n - 1][n - 1]);
    printf("static %ld\n", static_param(m, a[1], 3));

    /* the type name's bound and the VLA operand are evaluated */
    int k = 0;
    unsigned long s = sizeof(int[++k + 2]);
    int i = 1;
    unsigned long row = sizeof a[i++];
    printf("evaluated %d %lu %d %lu\n", k, s, i, row);

    printf("cube %ld\n", cube(2, 3, 4));
    printf("mixed %ld\n", mixed(6));

    void *q = (int (*)[m]) a + 1;
    printf("cast %d\n", (int)((char *)q - (char *)a));

    /* not an integer constant expression (a cast of a comparison of
       floating constants), so a variable length array of one element */
    int one[(int)(1.5 > 1)];
    one[0] = 9;
    printf("one %d %d\n", (int)sizeof one, one[0]);
    return 0;
}
