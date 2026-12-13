// Compound assignment and `++`/`--` through complex lvalues compute
// the address once (6.5.16.2p3): a side-effecting subscript is
// evaluated once, `*p++` and `*++p` differ as in 6.5.2.4/6.5.3.1, and
// `(*p)[i]` targets a row element. Returns 42.

int main(void) {
    int a[6];
    for (int i = 0; i < 6; i++)
        a[i] = i * 10;

    int i = 1;
    a[i++] += 100;
    if (i != 2 || a[1] != 110) return 1;

    int (*pa)[6] = &a;
    (*pa)[i++]++;
    if (i != 3 || a[2] != 21) return 2;

    int *p = a;
    *p++ += 5;
    if (a[0] != 5 || p != a + 1) return 3;
    *++p += 5;
    if (a[2] != 25 || p != a + 2) return 4;
    (*p)++;
    if (a[2] != 26) return 5;
    ++*p;
    if (a[2] != 27) return 6;

    int m[2][4];
    for (int x = 0; x < 2; x++)
        for (int y = 0; y < 4; y++)
            m[x][y] = x * 10 + y;
    int r = 1, c = 2;
    m[r++][c++] += 100;
    if (r != 2 || c != 3 || m[1][2] != 112) return 7;

    return 42;
}
