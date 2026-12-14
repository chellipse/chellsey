/* long double arithmetic on the x87 stack: + - * / in extended precision
   (operand order matters for - and /), the usual arithmetic conversions
   (long double outranks double and float), NaN-aware comparisons, unary
   minus as a sign flip, conditions, compound assignment and ++/--, ?:, and
   long double objects reached through pointers and arrays. */

long double third(long double x) { return x / 3; }

int main(void) {
    long double a = 10.0L, b = 4.0L;
    if (a - b != 6.0L || b - a != -6.0L) return 1;
    if (a / b != 2.5L || b / a != 0.4L) return 2;
    if (a * b != 40.0L || a + b != 14.0L) return 3;
    /* 1/3 carries 64 significant bits: neither double nor float has them */
    long double t = third(1.0L);
    if (t == 1.0 / 3.0 || t != 0x1.5555555555555556p-2L) return 4;
    if (t * 3 != 1.0L) return 5;
    /* 2^63 + 1 is exact in long double, not in double */
    long double big = 0x1p63L;
    if (big + 1 == big || (double)(big + 1) != (double)big) return 6;

    /* usual arithmetic conversions: the long double operand wins */
    double d = 0.1;
    float f = 0.1f;
    int i = 3;
    if (sizeof(d + t) != 16 || sizeof(f * t) != 16 || sizeof(i - t) != 16) return 10;
    if (d + 0.0L != (long double)d || f + 0.0L != (long double)f) return 11;
    if (0.1L - d == 0) return 12;
    if (i / 2.0L != 1.5L || 7 % 4 * 1.0L != 3) return 13;
    unsigned long long u = 18446744073709551615ULL;
    if (u + 0.0L != 0x1.fffffffffffffffep63L) return 14;
    if (u * 1.0 == u * 1.0L) return 15;

    /* NaN: unordered, so only != holds; infinities order */
    long double zero = 0.0L;
    long double nan = zero / zero;
    if (nan == nan || !(nan != nan)) return 20;
    if (nan < 1 || nan > 1 || nan <= 1 || nan >= 1 || nan == 1) return 21;
    long double inf = 1.0L / zero;
    if (!(inf > 0x1.fffffffffffffffep16383L) || !(-inf < -1e4000L)) return 22;
    if (!(1.0L < 2.0L) || !(2.0L <= 2.0L) || 2.0L > 2.0L || !(3.0L >= 2.0L)) return 23;
    if (!(1.0L != 2.0L) || 1.0L == 2.0L) return 24;
    if (!nan || !inf || zero || !-0.0L == 0) return 25;
    if ((nan ? 1 : 2) != 1 || (zero ? 1 : 2) != 2) return 26;
    if (!(nan || 0) || (zero && 1)) return 27;
    int loops = 0;
    for (long double x = 0.5L; x; x -= 0.25L)
        loops++;
    if (loops != 2) return 28;

    /* unary minus flips the sign bit: -0.0L is negative zero */
    long double nz = -zero;
    if (nz != 0 || 1 / nz != -inf || 1 / -nz != inf) return 30;
    if (-(-a) != a || +a != a) return 31;

    /* compound assignment and increments compute in long double */
    long double c = 1.0L;
    c += 0x1p-63L;
    if (c == 1.0L) return 40;
    c -= 0x1p-63L;
    c *= 3;
    c /= 4;
    if (c != 0.75L) return 41;
    if (c++ != 0.75L || c != 1.75L || ++c != 2.75L) return 42;
    if (c-- != 2.75L || --c != 0.75L) return 43;
    double dd = 1.0;
    dd += 0x1p-60L; /* computed in long double, rounded back to double */
    if (dd != 1.0) return 44;
    int n = 7;
    n *= 0.5L;
    if (n != 3) return 45;
    n += 0.75L;
    if (n != 3) return 46;

    /* ?: converts its arms to their common type */
    long double r = i > 0 ? 1.5L : 2;
    if (r != 1.5L || sizeof(i ? 1.0L : 1.0f) != 16 || (i ? 1 : 0.5L) != 1) return 50;

    /* objects: pointers, arrays (16-byte stride), pointer arithmetic */
    long double arr[4];
    for (int k = 0; k < 4; k++)
        arr[k] = k + 0x1p-62L;
    long double *p = arr;
    if (p[3] != 3 + 0x1p-62L || *(p + 1) != 1 + 0x1p-62L) return 60;
    *p += 1;
    if (arr[0] != 1 + 0x1p-62L || (char *)&arr[1] - (char *)&arr[0] != 16) return 61;
    long double sum = 0;
    for (long double *q = arr; q < arr + 4; ++q)
        sum += *q;
    if (sum != 7 + 0x1p-60L) return 62;
    long double m[2][3];
    m[1][2] = -0.5L;
    if (sizeof m != 96 || m[1][2] != -0.5L) return 63;
    return 0;
}
