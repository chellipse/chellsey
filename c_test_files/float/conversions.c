/* Conversions between floating and integer types of every width and
   signedness (6.3.1.4, 6.3.1.5): integer -> floating rounds to nearest-even;
   floating -> integer truncates toward zero; anything -> `_Bool` tests
   against zero; double <-> float rounds / widens exactly. */

double to_d_u64(unsigned long long v) { return v; }
float to_f_u64(unsigned long long v) { return v; }
double to_d_i64(long long v) { return v; }
float to_f_i32(int v) { return v; }
unsigned long long from_d_u64(double d) { return d; }
unsigned long long from_f_u64(float f) { return f; }
long long from_d_i64(double d) { return d; }
unsigned from_d_u32(double d) { return d; }
short from_f_i16(float f) { return f; }
unsigned char from_d_u8(double d) { return d; }
signed char from_d_i8(double d) { return d; }
_Bool to_bool(double d) { return d; }
_Bool f_to_bool(float f) { return f; }

int main(void) {
    /* integer -> floating, rounding to nearest-even */
    if (to_f_i32(16777217) != 16777216.0f) return 1;
    if (to_f_i32(16777219) != 16777220.0f) return 2;
    if (to_f_i32(-16777219) != -16777220.0f) return 3;
    if (to_d_i64(9223372036854775807LL) != 9223372036854775808.0) return 4;
    if (to_d_i64(-9223372036854775807LL - 1) != -9223372036854775808.0) return 5;
    /* u64 at and above 2^63, where the halving sequence keeps a sticky bit */
    if (to_d_u64(18446744073709551615ULL) != 18446744073709551616.0) return 6;
    if (to_d_u64(0x8000000000000400ULL) != 9223372036854775808.0) return 7;
    if (to_d_u64(0x8000000000000401ULL) != 9223372036854777856.0) return 8;
    if (to_d_u64(0x8000000000000C00ULL) != 9223372036854779904.0) return 9;
    if (to_d_u64(12345) != 12345.0) return 10;
    if (to_f_u64(0xFFFFFF7FFFFFFFFFULL) != 18446742974197923840.0f) return 11;
    if (to_f_u64(0xFFFFFF8000000001ULL) != 18446744073709551616.0f) return 12;
    unsigned int umax = 4294967295u;
    if ((double)umax != 4294967295.0 || (float)umax != 4294967296.0f) return 13;
    signed char sc = -5;
    unsigned char uc = 250;
    unsigned short us = 65535;
    if (sc * 1.0 != -5.0 || uc * 1.0f != 250.0f || us + 0.5 != 65535.5) return 14;
    _Bool t = 1;
    if (t + 0.25 != 1.25) return 15;

    /* floating -> integer, truncating toward zero */
    if ((int)2.7 != 2 || (int)-2.7 != -2 || (int)0.99f != 0 || (int)-0.99 != 0) return 16;
    if (from_d_i64(-1e18) != -1000000000000000000LL) return 17;
    if (from_d_u64(1e19) != 10000000000000000000ULL) return 18;
    if (from_d_u64(9223372036854775808.0) != 9223372036854775808ULL) return 19;
    if (from_d_u64(18446744073709549568.0) != 18446744073709549568ULL) return 20;
    if (from_d_u64(4.75) != 4) return 21;
    if (from_f_u64(1.8446743e19f) != 18446742974197923840ULL) return 22;
    if (from_d_u32(4e9) != 4000000000u) return 23;
    if (from_f_i16(-300.9f) != -300 || from_d_u8(200.5) != 200) return 24;
    if (from_d_i8(-128.7) != -128 || (char)65.9 != 'A') return 25;
    long long ll = -9.5;
    unsigned short ush = 65535.99;
    if (ll != -9 || ush != 65535) return 26;

    /* to `_Bool`: the `!= 0` test, NaN included */
    double zero = 0.0;
    if (to_bool(0.0) || to_bool(-0.0) || !to_bool(0.1) || !to_bool(-1e-300)) return 27;
    if (!to_bool(zero / zero) || !f_to_bool(1e-45f) || f_to_bool(-0.0f)) return 28;
    _Bool b = 0.5;
    if (b != 1 || (_Bool)0.0f != 0) return 29;

    /* double <-> float */
    float f = 0.1;
    if (f != 0.1f || (double)f == 0.1) return 30;
    double back = f;
    if (back != 0.100000001490116119384765625) return 31;
    float huge = 1e300;
    if (huge != 1.0f / 0.0f) return 32;
    float tiny = 1e-300;
    if (tiny != 0.0f) return 33;
    float tie = 1.00000005960464477539062500; /* exactly 1 + 2^-24: ties to even */
    if (tie != 1.0f) return 34;
    /* a `double` constant just above that tie is a double first (the excess
       is lost there), so the conversion still ties to even... */
    float above = 1.000000059604644775390625000001;
    if (above != 1.0f) return 35;
    /* ...unlike the same digits as a `float` constant */
    if (1.000000059604644775390625000001f != 1.00000011920928955078125f) return 37;
    if ((float)(double)0.3f != 0.3f) return 36;
    return 0;
}
