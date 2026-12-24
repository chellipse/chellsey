// flags: -std=c23

int main(void) {
    int n = 2;
    volatile struct S { double d; char *p; int i; } a[2][++n] = {};
    unsigned char bytes[n][3] = {};
    int ints[n] = {};
    if (n != 3) return 1;
    for (int i = 0; i < n; ++i) {
        if (ints[i]) return 2;
        for (int j = 0; j < 3; ++j)
            if (bytes[i][j]) return 3;
        for (int j = 0; j < 2; ++j)
            if (a[j][i].d != 0.0 || a[j][i].p != 0 || a[j][i].i) return 4;
    }
    return 0;
}
