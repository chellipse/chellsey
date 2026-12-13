/* Mixed char, short, int, long, and pointer parameters in register and stack
   slots, with negative narrow values on the stack to observe sign extension. */
long mix_signed(
    signed char a,
    short b,
    int c,
    long d,
    unsigned char e,
    unsigned short f,
    signed char g,
    short h,
    int i,
    long j,
    int *p
) {
    if (g >= 0 || h >= 0 || i >= 0 || j >= 0) return -1;
    *p += (int)g + (int)h;
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + d * 4 + (long)e * 5
         + (long)f * 6 + (long)g * 7 + (long)h * 8 + (long)i * 9 + j * 10;
}

long mix_odd(
    int a,
    int b,
    int c,
    int d,
    int e,
    int f,
    signed char g
) {
    signed char *gp = &g;
    *gp -= 3;
    return (long)a + (long)b * 2 + (long)c * 3 + (long)d * 4 + (long)e * 5
         + (long)f * 6 + (long)g * 11;
}

int main(void) {
    int acc = 500;
    long r1 = mix_signed(-2, -10, -20, -30l, 200, 40000, -17, -300, -70000, -1000000l, &acc);
    long r2 = mix_odd(1, 2, 3, 4, 5, 6, -12);
    long total = r1 + r2 * 13 + (long)acc * 17;
    long m = total % 251;
    if (m < 0) m += 251;
    return (int)m;
}
