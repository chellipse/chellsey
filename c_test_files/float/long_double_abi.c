/* SysV long double passing: class X87/X87UP arguments always go in memory,
   each in a 16-byte, 16-aligned stack slot, interleaved in source order
   with the integer and SSE arguments that overflow their registers; the
   result returns in st(0). Also calls into libc's own long double
   functions (gcc-compiled code on the other side of the boundary). */

long double frexpl(long double x, int *e);
long double ldexpl(long double x, int e);
long double modfl(long double x, long double *ip);
long double copysignl(long double x, long double y);
long double scalbnl(long double x, int n);
int isnanl(long double x);

long double first(long double a, long double b) { return a; }
long double second(long double a, long double b) { return b; }

/* an eightbyte stack int between long doubles forces alignment padding */
long double mixed(int i1, long double a, double d1, int i2, long i3, long double b, int i4,
                  int i5, int i6, float f1, int i7, long double c, char i8, double d2) {
    return i1 + a * 2 + d1 * 3 + i2 * 4 + i3 * 5 + b * 6 + i4 * 7 + i5 * 8 + i6 * 9 +
           f1 * 10 + i7 * 11 + c * 12 + i8 * 13 + d2 * 14;
}

long double sum8(long double a, long double b, long double c, long double d, long double e,
                 long double f, long double g, long double h) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h;
}

long double fact(int n) { return n <= 1 ? 1.0L : n * fact(n - 1); }

/* a long double forwarded through a chain of calls, mixing in doubles */
long double hop3(long double x) { return x + 0x1p-63L; }
double hop2(long double x, double y) { return (double)(hop3(x) - x) * y; }
long double hop1(double y, long double x) { return hop2(x, y) + x; }

long double unused_result(long double x) { return x * 2; }

int main(void) {
    if (first(1.5L, 2.5L) != 1.5L || second(1.5L, 2.5L) != 2.5L) return 1;
    long double m = mixed(1, 2.0L, 3.0, 4, 5, 6.0L, 7, 8, 9, 10.0f, 11, 12.0L, 13, 14.0);
    if (m != 1 + 4 + 9 + 16 + 25 + 36 + 49 + 64 + 81 + 100 + 121 + 144 + 169 + 196) return 2;
    if (sum8(1, 2, 3, 4, 5, 6, 7, 8) != 204) return 3;
    if (sum8(0x1p-63L, 0, 0, 0, 0, 0, 0, 1) != 8 + 0x1p-63L * 1) return 4;
    if (fact(20) != 2432902008176640000.0L) return 5;
    if (fact(25) != 15511210043330985984000000.0L) return 6;
    if (hop1(4.0, 1.0L) != 1.0L + 0x1p-61L) return 7;
    /* a discarded long double result still leaves the x87 stack balanced */
    for (int i = 0; i < 20; i++)
        unused_result(i);
    if (unused_result(3) != 6) return 8;

    /* libc */
    int e = 0;
    long double mant = frexpl(48.0L + 0x1p-58L, &e);
    if (mant != 0.75L + 0x1p-64L || e != 6) return 10;
    if (ldexpl(0.75L, 4) != 12.0L || scalbnl(1.0L, -16445) != 0x1p-16445L) return 11;
    long double ip = 0;
    long double frac = modfl(-3.75L - 0x1p-60L, &ip);
    if (frac != -0.75L - 0x1p-60L || ip != -3.0L) return 12;
    if (copysignl(3.0L, -0.0L) != -3.0L || 1 / copysignl(0.0L, -1.0L) > 0) return 13;
    long double zero = 0;
    if (!isnanl(zero / zero) || isnanl(1.0L)) return 14;
    return 0;
}
