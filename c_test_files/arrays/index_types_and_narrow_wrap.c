// Subscripts accept every integer type (6.5.2.1p2), with the usual
// conversions and sign/zero extension on load; negative indices from
// a mid-array pointer are in range. Narrow array elements wrap on
// `++`/`--`/compound assignment without disturbing neighbours.
// Returns 42.

int main(void) {
    int a[300];
    for (int i = 0; i < 300; i++)
        a[i] = i;

    unsigned char uc = 200;
    if (a[uc] != 200) return 1;
    _Bool bt = 1;
    if (a[bt] != 1) return 2;
    if (a[(_Bool)200] != 1) return 3;
    if (a[(unsigned char)300] != 44) return 4;
    unsigned short us = 150;
    if (a[us] != 150) return 5;
    unsigned long ul = 250;
    if (a[ul] != 250) return 6;
    long li = 299;
    if (a[li] != 299) return 7;

    int *p = &a[100];
    if (p[-1] != 99) return 8;
    if (p[-100] != 0) return 9;
    int neg = -10;
    if (p[neg] != 90) return 10;

    unsigned short w[3];
    w[0] = 0; w[1] = 65535; w[2] = 1;
    w[1]++;
    if (w[1] != 0 || w[2] != 1) return 11;
    w[2]--;
    if (w[2] != 0) return 12;

    signed char sc[2];
    sc[0] = 127; sc[1] = -128;
    sc[0]++;
    if (sc[0] != -128) return 13;
    sc[1]--;
    if (sc[1] != 127) return 14;

    _Bool b[2];
    b[0] = 2; b[1] = 0;
    if (b[0] != 1 || b[1] != 0) return 15;
    b[0]++;
    if (b[0] != 1) return 16;

    return 42;
}
