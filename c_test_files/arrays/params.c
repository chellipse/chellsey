// ME-8 batch 3: array parameters are adjusted to pointers (6.7.6.3p7), so an
// array argument passes its first element's address and the callee writes
// through to the caller's object. Returns 47.

int sum(int a[], int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
        s += a[i];
    return s;
}

// the declared size is ignored; the parameter is a plain `int *`
int fill(int a[100], int n, int v) {
    while (n--)
        *a++ = v;
    return 0;
}

// only the outermost rank adjusts: `int (*)[3]`, stepping 3 ints per row
int trace(int m[][3], int n) {
    int t = 0;
    for (int i = 0; i < n; i++)
        t += m[i][i];
    return t;
}

int middle(int *p) {
    return p[1];
}

int main(void) {
    int a[5];
    fill(a, 5, 2);
    a[4] = 10;
    if (sum(a, 5) != 18) return 1;
    if (sum(a + 3, 2) != 12) return 2;
    if (middle(a) != 2 || middle(&a[3]) != 10) return 3;

    int m[3][3];
    for (int i = 0; i < 3; i++)
        fill(m[i], 3, i + 1);
    if (trace(m, 3) != 6) return 4;
    if (sum(m[2], 3) != 9) return 5;

    return sum(a, 5) + trace(m, 3) + sum(m[1], 3) + 17;
}
