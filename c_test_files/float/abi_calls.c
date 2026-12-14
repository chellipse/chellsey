/* SysV float/double argument passing: xmm0-7 then eightbyte stack slots,
   counted independently of the integer registers; float and double returns
   in xmm0; and calls into libc's own float functions (gcc-compiled code on
   the other side of the boundary). */

double copysign(double x, double y);
float copysignf(float x, float y);
double ldexp(double x, int e);
float ldexpf(float x, int e);
double frexp(double x, int *e);
double modf(double x, double *ip);
float modff(float x, float *ip);
float scalbnf(float x, int n);

double sum10(double a, double b, double c, double d, double e, double f, double g,
             double h, double i, double j) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i + 10 * j;
}

/* ints and floats interleaved: 8 ints (two on the stack) and 10 floats (two
   on the stack), stack slots in source order */
double mixed(int i1, float f1, long i2, double f2, char i3, float f3, int i4, double f4,
             short i5, float f5, long long i6, double f6, unsigned i7, float f7,
             double f8, int i8, float f9, double f10) {
    return i1 + f1 * 2 + i2 * 3 + f2 * 4 + i3 * 5 + f3 * 6 + i4 * 7 + f4 * 8 + i5 * 9 +
           f5 * 10 + i6 * 11 + f6 * 12 + i7 * 13 + f7 * 14 + f8 * 15 + i8 * 16 + f9 * 17 +
           f10 * 18;
}

float third(float x) { return x / 3; }
double half(double x) { return x / 2; }
float pick(int which, float a, double b) { return which ? a : b; }

double fact(int n) { return n <= 1 ? 1.0 : n * fact(n - 1); }

/* a float argument forwarded through a chain of calls */
float hop3(float x) { return x + 0.5f; }
float hop2(float x, double y) { return hop3(x) * (float)y; }
double hop1(double y, float x) { return hop2(x, y) + y; }

int main(void) {
    if (sum10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10) != 385.0) return 1;
    if (sum10(0.5, 0, 0, 0, 0, 0, 0, 0, 0, 0.25) != 3.0) return 2;
    double m = mixed(1, 1.5f, 2, 2.5, 3, 3.5f, 4, 4.5, 5, 5.5f, 6, 6.5, 7, 7.5f, 8.5, 8,
                     9.5f, 10.5);
    if (m != 1 + 3.0 + 6 + 10.0 + 15 + 21.0 + 28 + 36.0 + 45 + 55.0 + 66 + 78.0 + 91 +
                 105.0 + 127.5 + 128 + 161.5 + 189.0)
        return 3;
    if (third(9.0f) != 3.0f || third(1.0f) != 1.0f / 3.0f) return 4;
    if (half(3) != 1.5) return 5;
    if (pick(1, 0.1f, 0.2) != 0.1f || pick(0, 0.1f, 0.2) != (float)0.2) return 6;
    if (fact(20) != 2432902008176640000.0) return 7;
    if (fact(25) != 15511210043330985984000000.0) return 8;
    if (hop1(2.0, 1.25f) != 5.5) return 9;

    /* libc */
    if (copysign(3.0, -0.0) != -3.0 || copysignf(-2.0f, 1.0f) != 2.0f) return 10;
    if (ldexp(0.75, 4) != 12.0 || ldexpf(1.5f, -1) != 0.75f) return 11;
    int e = 0;
    double mant = frexp(48.0, &e);
    if (mant != 0.75 || e != 6) return 12;
    double ip = 0.0;
    double frac = modf(-3.75, &ip);
    if (frac != -0.75 || ip != -3.0) return 13;
    float fip = 0.0f;
    if (modff(2.5f, &fip) != 0.5f || fip != 2.0f) return 14;
    if (scalbnf(1.0f, 10) != 1024.0f) return 15;
    if (1.0 / copysign(0.0, -1.0) > 0) return 16;
    return 0;
}
