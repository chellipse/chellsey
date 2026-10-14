// Array bounds must use C integer conversions, including unsigned comparison.
// -1u is UINT_MAX, so the bound is 1 rather than 2. Returns 0.

int main(void) {
    int a[(-1u < 1) + 1];
    a[0] = 7;
    if ((long)(&a + 1) - (long)&a != 4) return 1;
    if (a[0] != 7) return 2;
    return 0;
}
