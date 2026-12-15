/* Constants a folder meets once locals are SSA values: branches and
   switches on known values, loop variables that stay constant, unsigned
   wraparound, shifts up to 63, division and remainder by known divisors
   (negative ones included), conversions of constants between integer
   and floating types, and signed zeros and infinities through joins. */
int printf(const char *, ...);

static int branches(void) {
    int mode = 3, r = 0;
    if (mode > 2)
        r += 10;
    else
        r += 1000;
    switch (mode * 2) {
    case 4:
        r += 1;
        break;
    case 6:
        r += 2;
        /* fallthrough */
    case 7:
        r += 4;
        break;
    default:
        r += 100;
    }
    return r;
}

static long loops(int n) {
    long step = 7, base = 100, acc = 0;
    for (int i = 0; i < n; i++) {
        acc += step * i + base;
        if (step != 7)
            base = -1;
    }
    return acc;
}

static unsigned long arith(void) {
    unsigned u = 0;
    u -= 1;
    unsigned char c = 250;
    c += 10;
    long s = 1L << 62;
    unsigned long big = 1UL << 63;
    long q = -7 / 2, m = -7 % 2, q2 = 7 / -2, m2 = 7 % -2;
    unsigned long ud = 0xFFFFFFFFFFFFFFFFUL / 3, um = 0xFFFFFFFFFFFFFFFFUL % 1000;
    return u + c + (s >> 61) + (big >> 63) + (unsigned long)(q * 1000 + m * 100 + q2 * 10 + m2) +
           ud % 997 + um;
}

static double floats(int k) {
    double z = 0.0, nz = -0.0, inf = 1.0 / 0.25;
    float f = 16777217.0f;
    double big = 1e308 * 10.0;
    long t = (long)-2.75, u = (long)(unsigned)3.99;
    double from_int = (double)9007199254740993L;
    double pick = k ? z : nz;
    return pick + inf + f + (big > 1e308) + t * 10 + u + from_int / 1e15;
}

static int signs(int k) {
    double zero = k > 5 ? 0.0 : -0.0;
    return 1.0 / zero > 0;
}

int main(void) {
    printf("%d %ld %ld %lu\n", branches(), loops(0), loops(9), arith());
    printf("%.6f %.6f %d %d\n", floats(0), floats(1), signs(9), signs(1));
    return 0;
}
