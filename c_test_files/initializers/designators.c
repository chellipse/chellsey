/* Array designators (N3220 6.7.10p6, p18–p20): `[i] = v` positions the
   list, later initializers override earlier ones, initialization continues
   after a designated element, nested designators reach into sub-arrays and
   continue inside them, and an unknown bound grows to the highest index. */
int bump(int *n) {
    return ++*n;
}

int check(const int *flat, const int *want, int n) {
    for (int i = 0; i < n; i++)
        if (flat[i] != want[i])
            return i + 1;
    return 0;
}

int main(void) {
    int a[6] = {[4] = 40, [1] = 10, 11, 12};
    int want_a[6] = {0, 10, 11, 12, 40, 0};
    if (check(a, want_a, 6))
        return 1;

    // later initializers for the same element override earlier ones
    int o[4] = {1, 2, 3, [1] = 20, [0] = 10};
    int want_o[4] = {10, 20, 3, 0};
    if (check(o, want_o, 4))
        return 2;

    // the bound is one past the highest index named or reached
    int sparse[] = {[9] = 1, [2] = 2, 3};
    if (sizeof sparse != 10 * sizeof(int) || sparse[3] != 3 || sparse[9] != 1)
        return 3;
    int back[] = {1, 2, 3, [0] = 7};
    if (sizeof back != 3 * sizeof(int) || back[0] != 7)
        return 4;

    // designators are integer constant expressions of any integer type
    long e[8] = {[sizeof(int)] = 4, [2 + 1] = 3, [7u] = 7, ['\1'] = 1};
    if (e[4] != 4 || e[3] != 3 || e[7] != 7 || e[1] != 1 || e[0] || e[5])
        return 5;

    // nested designators continue inside the sub-array, then the outer list
    int m[3][3] = {[0][1] = 5, 6, 7, 8, [2] = {9}, [1][2] = 10};
    int want_m[9] = {0, 5, 6, 7, 8, 10, 9, 0, 0};
    if (check(&m[0][0], want_m, 9))
        return 6;

    // a designated row may be braced, elided, or partly given
    int r[3][2] = {[2] = {1, 2}, [0] = 3, 4, 5};
    int want_r[6] = {3, 4, 5, 0, 1, 2};
    if (check(&r[0][0], want_r, 6))
        return 7;

    // each initializer, overridden or not, is evaluated once
    int n = 0;
    int calls[3] = {[2] = bump(&n), [0] = bump(&n) * 0 + 100};
    if (n != 2 || calls[0] != 100 || calls[1] != 0 || (calls[2] != 1 && calls[2] != 2))
        return 8;

    return a[4] + o[0] + m[1][2];
}
