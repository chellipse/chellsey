/* Floating constants (6.4.4.2): decimal and hexadecimal spellings, the `f`
   suffix, and each value rounded once, to nearest-even, in its own type. */

int putchar(int c);

void put_uint(unsigned long long v) {
    if (v >= 10)
        put_uint(v / 10);
    putchar('0' + (int)(v % 10));
}

/* six decimals, truncated */
void put_fixed(double x) {
    if (x < 0) {
        putchar('-');
        x = -x;
    }
    unsigned long long ip = (unsigned long long)x;
    put_uint(ip);
    putchar('.');
    double frac = x - (double)ip;
    for (int i = 0; i < 6; i++) {
        frac = frac * 10;
        int d = (int)frac;
        putchar('0' + d);
        frac = frac - d;
    }
    putchar('\n');
}

int main(void) {
    double a = 0.1;
    float b = 0.1f;
    if (a == b) return 1; /* 0.1f is the float nearest 0.1, not the double */
    if ((float)a != b) return 2;
    if (1e3 != 1000.0 || .5 != 0.5 || 5. != 5.0 || 1E-2 != 0.01) return 3;
    if (0x1p0 != 1.0 || 0x1.8p1 != 3.0 || 0x.8p1 != 1.0 || 0x10p-4 != 1.0) return 4;
    if (0X1.Ap+2 != 6.5 || 0x1P-2f != 0.25f) return 5;
    if (0x1.fffffep127f != 3.4028234663852886e38f) return 6;
    /* the smallest subnormal, and half of it rounding to even (zero) */
    if (0x1p-1074 == 0.0 || 4.9406564584124654e-324 != 0x1p-1074) return 7;
    if (0x1p-1075 != 0.0 || 0x1.8p-1075 != 0x1p-1074) return 8;
    if (1.7976931348623157e308 != 0x1.fffffffffffffp1023) return 9;
    /* digits just above the float tie 1 + 2^-24: one rounding goes up, a
       detour through double (which drops the excess) would tie to even */
    if (1.0000000596046448789620666e0f != 1.00000011920928955078125f) return 10;
    if (0x1.000001p0f != 1.0f || 0x1.000003p0f != 1.0000002384185791015625f) return 11;
    if (0x1.00000100000000000000000000000000000001p0f != 1.00000011920928955078125f)
        return 12;
    if (sizeof 1.0 != 8 || sizeof 1.0f != 4 || sizeof 0x1p3f != 4) return 13;
    if (123456789.0f != 123456792.0f) return 14;

    put_fixed(3.14159265358979);
    put_fixed(0x1.8p-3);
    put_fixed(-2.5e-3);
    put_fixed(1e15 + 0.5);
    put_fixed(0.1f);
    return 0;
}
