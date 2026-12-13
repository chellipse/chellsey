// Pointer-to-array-of-pointers and arrays of pointers to arrays
// (6.7.6): `(*p)[2][3]` steps over a whole 2x3 pointer array,
// `int (*rows[2])[3]` holds a pointer to each row, and a pointer to
// such a rows array walks them. Returns 42.

int main(void) {
    int a[2][3];
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 3; j++)
            a[i][j] = i * 10 + j;

    int *ptrs[2][3];
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 3; j++)
            ptrs[i][j] = &a[i][j];

    int *(*p)[2][3] = &ptrs;
    if (*(*p)[0][0] != 0) return 1;
    if (*(*p)[1][2] != 12) return 2;
    if (*(**p)[1] != 1) return 3;
    if ((char *)(p + 1) - (char *)p != 48) return 4;

    int (*rows[2])[3];
    rows[0] = &a[0];
    rows[1] = &a[1];
    if ((*rows[1])[2] != 12) return 5;
    (*rows[0])[0] = 99;
    if (a[0][0] != 99) return 6;
    if ((char *)(rows + 1) - (char *)rows != 8) return 7;

    int (**pp)[3] = rows;
    if ((**pp)[1] != 1) return 8;
    if ((*pp)[1][2] != 12) return 9;

    return 42;
}
