// Nested declarators (6.7.6): parentheses regroup the derivations, so
// `int (*p)[3]` is a pointer to an array of 3 while `int *q[3]` is an array
// of 3 pointers. Pointers to arrays step by the whole row; they appear in
// parameters, casts (abstract declarators, 6.7.7), and a function's return
// type, and parenthesized names declare plain objects. Returns 0.

int sum_rows(int (*)[3], int);

int sum_rows(int (*m)[3], int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
        for (int j = 0; j < 3; j++)
            s += m[i][j];
    return s;
}

// the same parameter type, spelled as an adjusted array
int corner(int m[][3], int (last)) {
    return m[last][2];
}

// a function returning a pointer to an array of 3 ints
int (*row(int (*m)[3], int i))[3] {
    return m + i;
}

int (twice)(int v) {
    return 2 * v;
}

int main(void) {
    int a[3];
    a[0] = 1;
    a[1] = 2;
    a[2] = 3;
    int (*p)[3] = &a;
    if ((*p)[1] != 2 || p[0][2] != 3) return 1;
    // a pointer to an array steps by the whole array; an array of pointers'
    // elements step by one pointer
    if ((char *)(p + 1) - (char *)p != 12) return 2;
    int *q[3];
    q[0] = &a[2];
    q[1] = &a[0];
    if (*q[0] != 3 || *q[1] != 1) return 3;
    if ((char *)(q + 1) - (char *)q != 8) return 4;

    int m[2][3];
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 3; j++)
            m[i][j] = 10 * i + j;
    int (*r)[3] = m;
    if (r[1][2] != 12 || (*(r + 1))[0] != 10) return 5;
    if (sum_rows(m, 2) != 36) return 6;
    if (corner(m, 1) != 12) return 7;
    if ((*row(m, 1))[1] != 11 || row(m, 0) != m) return 8;

    // a pointer to an array of pointers
    int *(*pp)[3] = &q;
    if (*(*pp)[1] != 1) return 9;

    // casts with abstract declarators: real pairs, round-tripped through
    // `void *` (the cast must not invent subarrays that don't exist), and an
    // int's bytes as a char array
    int four[2][2];
    four[0][0] = 5;
    four[0][1] = 6;
    four[1][0] = 7;
    four[1][1] = 8;
    void *vf = four;
    int (*pairs)[2] = (int (*)[2])vf;
    if (pairs[1][0] != 7 || ((int (*)[2])(void *)&four)[1][1] != 8) return 10;
    int x = 0x01020304;
    unsigned char (*bytes)[4] = (unsigned char (*)[4])&x;
    if ((*bytes)[0] != 4 || (*bytes)[3] != 1) return 11;
    if ((int (*)[3])0 != 0) return 12;

    // parenthesized names declare the plain object
    int (y) = 5;
    int ((z)) = twice(y);
    int *(w) = &z;
    if (*w != 10) return 13;

    return 0;
}
