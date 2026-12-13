// Array parameters are adjusted to pointers (6.7.6.3p7) before
// `sizeof` sees them: `int a[10]`, `int a[][4]`, and `int *a[5]`
// parameters have pointer size, while `*a` still has the row type.
// Redeclaring the same parameter with a different bound is the same
// adjusted type. Returns 42.

int sz_flat(int a[10]) { return sizeof(a); }
int sz_2d(int a[][4]) { return sizeof(a); }
int sz_row(int a[][4]) { return sizeof(*a); }
int sz_pa(int (*a)[4]) { return sizeof(a); }
int sz_pa_deref(int (*a)[4]) { return sizeof(*a); }
int sz_ptrarr(int *a[5]) { return sizeof(a); }
int sz_ptrarr_elem(int *a[5]) { return sizeof(*a); }
int get_at(int (*a[2])[3], int i) { return (*a[i])[1]; }

int main(void) {
    int a[10];
    for (int i = 0; i < 10; i++)
        a[i] = i;
    int m[3][4];
    m[0][0] = 1;

    if (sz_flat(a) != 8) return 1;
    if (sizeof(a) != 40) return 2;
    if (sz_2d(m) != 8) return 3;
    if (sz_row(m) != 16) return 4;
    if (sz_pa(m) != 8) return 5;
    if (sz_pa_deref(m) != 16) return 6;

    int *arr[5];
    arr[0] = &a[0];
    if (sz_ptrarr(arr) != 8) return 7;
    if (sz_ptrarr_elem(arr) != 8) return 8;
    if (sizeof(arr) != 40) return 9;

    int n[2][3];
    n[0][1] = 11;
    n[1][1] = 21;
    int (*rows[2])[3];
    rows[0] = &n[0];
    rows[1] = &n[1];
    if (get_at(rows, 0) != 11) return 10;
    if (get_at(rows, 1) != 21) return 11;

    return 42;
}
