/* Shift count operand may legitimately be wider than the left operand's
   promoted type (N3220 6.5.8p3): e.g. 32-bit `int` or 8-bit `char` shifted by
   `long`, `unsigned long`, pointer difference, or a wide call result, plus
   compound assignments `<<=` and `>>=`. */

unsigned long get_shift_u64(int k) {
    return (unsigned long)k;
}

long get_shift_i64(int k) {
    return (long)k;
}

int main(void) {
    int a = 1;
    long l = 5l;
    unsigned long ul = 4ul;
    int arr[8];
    long diff = &arr[3] - &arr[0]; /* ptrdiff_t == long == 3 */

    int r1 = a << l;                      /* 32 */
    int r2 = a << ul;                     /* 16 */
    int r3 = a << diff;                   /* 8 */
    int r4 = a << get_shift_u64(6);       /* 64 */
    int r5 = (256 >> get_shift_i64(3));   /* 32 */

    /* Narrow (8-bit) left operands promote to int; shift count is still 64-bit. */
    signed char sc = -64;
    unsigned char uc = 3;
    int r6 = sc >> l;                     /* -2 */
    int r7 = uc << ul;                    /* 48 */

    /* Compound shift assignments with wide right-hand counts. */
    int x = 3;
    x <<= ul;                             /* 48 */
    x >>= diff;                           /* 6 */
    unsigned char b = 1;
    b <<= get_shift_u64(4);               /* 16 */
    b >>= get_shift_i64(1);               /* 8 */

    int total = r1 + r2 + r3 + r4 + r5 + r6 + r7 + x + (int)b;
    /* 32 + 16 + 8 + 64 + 32 - 2 + 48 + 6 + 8 = 212 */
    return total;
}
