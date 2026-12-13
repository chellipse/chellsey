/* N3220 6.5.15p6: the conditional retains the known array bound. */
int main(void) {
    int a[2][3];
    int (*p)[] = a;
    int (*q)[3] = a;
    if ((1 ? p : q) + 1 != a + 1) return 1;
    if ((0 ? q : p) + 1 != a + 1) return 2;
    if (p < q || p > q || !(p <= q) || !(p >= q)) return 3;
    int (*nested)[][3] = &a;
    (*nested)[1][2] = 7;
    int (*cast)[] = (int (*)[])q;
    (*cast)[0] = 5;
    return a[1][2] + a[0][0];
}
