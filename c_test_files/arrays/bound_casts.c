// Integer casts are permitted in integer constant array bounds. Each cast
// below produces a one-element array after narrowing or bool conversion.
// Returns 0.

int main(void) {
    int a[(unsigned char)257];
    int b[(short)65535 + 2];
    int c[(_Bool)256];
    a[0] = 7;
    b[0] = 11;
    c[0] = 13;
    if ((long)(&a + 1) - (long)&a != 4) return 1;
    if ((long)(&b + 1) - (long)&b != 4) return 2;
    if ((long)(&c + 1) - (long)&c != 4) return 3;
    if (a[0] != 7 || b[0] != 11 || c[0] != 13) return 4;
    return 0;
}
