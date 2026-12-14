/* Conversions between long double and every integer width (both
   signednesses, including the u64 range above 2^63 that fild/fistp do not
   cover directly), float and double (exact widening, one rounding when
   narrowing), and bool; integer -> long double is always exact. */

long double from_u64(unsigned long long v) { return v; }
long double from_i64(long long v) { return v; }
unsigned long long to_u64(long double x) { return x; }
long long to_i64(long double x) { return x; }

int main(void) {
    /* integer -> long double: exact for all 64-bit values */
    if (from_u64(18446744073709551615ULL) != 0x1.fffffffffffffffep63L) return 1;
    if (from_u64(9223372036854775808ULL) != 0x1p63L) return 2;
    if (from_u64(9223372036854775809ULL) != 0x1p63L + 1) return 3;
    if (from_u64(0) != 0 || from_u64(1) != 1) return 4;
    if (from_i64(-9223372036854775807LL - 1) != -0x1p63L) return 5;
    if (from_i64(-1) != -1 || from_i64(9223372036854775807LL) != 0x1p63L - 1) return 6;
    unsigned char uc = 255;
    signed char sc = -128;
    unsigned short us = 65535;
    short ss = -32768;
    unsigned ui = 4294967295u;
    int si = -2147483647 - 1;
    long double l = uc;
    if (l != 255) return 7;
    l = sc;
    if (l != -128) return 8;
    l = us + 0.0L;
    if (l != 65535) return 9;
    l = ss;
    if (l != -32768) return 10;
    l = ui;
    if (l != 4294967295.0L) return 11;
    l = si;
    if (l != -2147483648.0L) return 12;
    if ((long double)(char)'a' != 97) return 13;

    /* long double -> integer: truncation toward zero */
    if (to_i64(-2.75L) != -2 || to_i64(2.75L) != 2 || to_i64(-0.5L) != 0) return 20;
    if (to_i64(0x1p63L - 1) != 9223372036854775807LL) return 21;
    if (to_i64(-0x1p63L) != -9223372036854775807LL - 1) return 22;
    if (to_u64(0x1.fffffffffffffffep63L) != 18446744073709551615ULL) return 23;
    if (to_u64(0x1p63L) != 9223372036854775808ULL) return 24;
    if (to_u64(0x1p63L + 1) != 9223372036854775809ULL) return 25;
    if (to_u64(0x1p62L + 1.5L) != 4611686018427387905ULL) return 19;
    if (to_u64(0x1p63L - 0.5L) != 9223372036854775807ULL) return 26;
    if (to_u64(12345.999L) != 12345) return 27;
    unsigned char c8 = 255.9L;
    signed char s8 = -128.9L;
    unsigned short c16 = 65535.5L;
    short s16 = -32768.25L;
    unsigned c32 = 4294967295.75L;
    int s32 = -2147483648.5L;
    if (c8 != 255 || s8 != -128 || c16 != 65535 || s16 != -32768) return 28;
    if (c32 != 4294967295u || s32 != -2147483647 - 1) return 29;
    /* truncation must not depend on (or disturb) the rounding mode */
    if ((int)2.5L != 2 || (int)3.5L != 3 || (int)-2.5L != -2 || (long)1.999L != 1) return 30;
    long double half = 0.5L;
    if (half + half != 1 || (int)(half * 5) != 2) return 31;

    /* bool: compares unequal to zero */
    _Bool b = 0.25L;
    if (!b || (_Bool)0.0L || (_Bool)-0.0L || !(_Bool)(0.0L / 0.0L)) return 32;

    /* float/double -> long double: exact */
    double d = 0.1;
    float f = 0.1f;
    long double ld = d;
    if (ld != 0x1.999999999999ap-4L) return 40;
    ld = f;
    if (ld != 0x1.99999ap-4L) return 41;
    ld = 0x1p-1074;
    if (ld != 0x1p-1074L || ld / 2 == 0) return 42;
    ld = 0x1p-149f;
    if (ld != 0x1p-149L) return 43;

    /* long double -> double/float: one correct rounding */
    long double x = 1.0L + 0x1p-53L + 0x1p-63L; /* just above a double tie */
    if ((double)x != 1.0 + 0x1p-52) return 50;
    long double y = 1.0L + 0x1p-53L; /* exactly a tie: to even */
    if ((double)y != 1.0) return 51;
    long double z = 1.0L + 0x1p-24L + 0x1p-60L; /* a double detour would tie */
    if ((float)z != 1.0f + 0x1p-23f) return 52;
    if ((float)(double)z != 1.0f) return 53;
    if ((double)0.1L != 0.1 || (float)0.1L != 0.1f) return 54;
    double dmax = 0x1.fffffffffffffp1023L;
    if (dmax != 0x1.fffffffffffffp1023) return 55;
    double dsub = 0x1p-1074L * 1.5L; /* subnormal tie rounds to even */
    if (dsub != 0x1p-1073) return 57;
    float fl = 0x1.fffffep127L;
    if (fl != 0x1.fffffep127f) return 58;
    float fneg = -0x1.000001p0L;
    if (fneg != -1.0f) return 59;
    return 0;
}
