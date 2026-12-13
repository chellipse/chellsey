/* A shift count is promoted on its own (N3220 6.5.8p3): a 64-bit count
   on a 32-bit or narrower left operand keeps the left operand's type. */
long two(void) {
    return 2;
}

int main(void) {
    unsigned long n = 3;
    long m = 2;
    int a[5];
    int *hi = &a[4];
    int *lo = &a[1];
    unsigned char c = 3;

    if ((1 << n) != 8) return 1;
    if ((64 >> m) != 16) return 2;
    if ((1 << (sizeof(int) - 1)) != 8) return 3;
    if ((1 << (hi - lo)) != 8) return 4;
    if ((-64 >> two()) != -16) return 5;
    if ((1u << (alignof(long) - 1)) != 128u) return 6;
    if ((c << n) != 24) return 7;
    int x = 1;
    x <<= n;
    if (x != 8) return 8;
    x >>= m;
    if (x != 2) return 9;
    return 0;
}
