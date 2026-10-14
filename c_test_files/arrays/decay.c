// ME-8 batch 3: array-to-pointer decay (6.3.2.1p3) wherever an array is read
// as a value, and its one exception: `&a` keeps the array type, so it has
// the same address but steps by the whole array. Returns 31.

int main(void) {
    int a[4];
    a[0] = 5; a[1] = 6; a[2] = 7; a[3] = 8;

    // decay in initializers, assignments, arithmetic, and comparisons
    int *p = a;
    if (p != &a[0] || *a != 5 || *(a + 2) != 7) return 1;
    p = a + 1;
    if (*p != 6 || p - a != 1 || a == p || !(a < p)) return 2;

    // a walk to the one-past-the-end pointer
    int sum = 0;
    for (int *q = a; q != a + 4; q++)
        sum += *q;
    if (sum != 26) return 3;

    // `&a` is the same address with type `int (*)[4]`: +1 skips 16 bytes
    if ((long)&a != (long)a) return 4;
    if ((long)(&a + 1) - (long)a != 16) return 5;
    if (*&a != a || (*&a)[3] != 8) return 6;

    // an array operand of `!`, `&&`, `?:`, and `,` decays too
    if (!a) return 7;
    if (!(a && 1)) return 8;
    int *r = sum ? a : p;
    if (r != a) return 9;
    r = (sum, a + 3);
    if (*r != 8) return 10;

    // writes through a decayed pointer reach the array
    *p = 20;
    p[1] = 0;
    return a[1] + a[2] + a[3] + a[0] - 2;
}
