/* <float.h> (5.2.4.2.2): the integer-valued macros of all three types,
   and the C11 `*_HAS_SUBNORM` / `*_TRUE_MIN` pair -- on this target every
   type has subnormals, so each `*_TRUE_MIN` is the smallest positive
   subnormal (one least-significant bit), below the smallest normalized
   `*_MIN`, in its own type. */

#include <float.h>
#include <string.h>

_Static_assert(FLT_RADIX == 2 && FLT_EVAL_METHOD == 0, "common");
_Static_assert(FLT_DIG == 6 && DBL_DIG == 15 && LDBL_DIG == 18, "digits");
_Static_assert(FLT_MANT_DIG == 24 && DBL_MANT_DIG == 53 && LDBL_MANT_DIG == 64, "mantissas");
_Static_assert(FLT_MAX_EXP == 128 && DBL_MAX_EXP == 1024 && LDBL_MAX_EXP == 16384, "max exp");
_Static_assert(FLT_MIN_EXP == -125 && DBL_MIN_EXP == -1021 && LDBL_MIN_EXP == -16381, "min exp");
_Static_assert(FLT_MAX_10_EXP == 38 && DBL_MAX_10_EXP == 308 && LDBL_MAX_10_EXP == 4932, "max 10 exp");
_Static_assert(FLT_MIN_10_EXP == -37 && DBL_MIN_10_EXP == -307 && LDBL_MIN_10_EXP == -4931, "min 10 exp");
_Static_assert(FLT_DECIMAL_DIG == 9 && DBL_DECIMAL_DIG == 17 && LDBL_DECIMAL_DIG == 21, "decimal digits");
_Static_assert(DECIMAL_DIG == 21, "widest decimal digits");
_Static_assert(FLT_HAS_SUBNORM == 1 && DBL_HAS_SUBNORM == 1 && LDBL_HAS_SUBNORM == 1, "subnormals");
_Static_assert(sizeof(FLT_TRUE_MIN) == sizeof(float), "FLT_TRUE_MIN is float");
_Static_assert(sizeof(DBL_TRUE_MIN) == sizeof(double), "DBL_TRUE_MIN is double");
_Static_assert(sizeof(LDBL_TRUE_MIN) == sizeof(long double), "LDBL_TRUE_MIN is long double");

int main(void) {
    if (FLT_ROUNDS != 1) return 14; /* clang's is not a literal, so not in an assertion */
    if (!(FLT_MAX > 0.0f && DBL_MAX > 0.0 && LDBL_MAX > 0.0L)) return 1;
    if (!(FLT_MIN > 0.0f && DBL_MIN > 0.0 && LDBL_MIN > 0.0L)) return 2;
    if (!(FLT_EPSILON > 0.0f && DBL_EPSILON > 0.0 && LDBL_EPSILON > 0.0L)) return 3;
    if (FLT_TRUE_MIN <= 0.0f || FLT_TRUE_MIN >= FLT_MIN) return 4;
    if (DBL_TRUE_MIN <= 0.0 || DBL_TRUE_MIN >= DBL_MIN) return 5;
    if (LDBL_TRUE_MIN <= 0.0L || LDBL_TRUE_MIN >= LDBL_MIN) return 6;

    float f = FLT_TRUE_MIN;
    double d = DBL_TRUE_MIN;
    unsigned int fbits;
    unsigned long long dbits;
    memcpy(&fbits, &f, sizeof fbits);
    memcpy(&dbits, &d, sizeof dbits);
    if (fbits != 1u) return 7;
    if (dbits != 1ull) return 8;

    /* the 80-bit x87 form: significand 1, exponent field 0 */
    long double l = LDBL_TRUE_MIN;
    unsigned char lbytes[sizeof(long double)];
    memcpy(lbytes, &l, sizeof lbytes);
    if (lbytes[0] != 1) return 9;
    for (int i = 1; i < 10; i++)
        if (lbytes[i] != 0) return 10;

    /* doubling the smallest subnormal is still subnormal, below `*_MIN` */
    if (!(2.0f * FLT_TRUE_MIN < FLT_MIN)) return 11;
    if (!(2.0 * DBL_TRUE_MIN < DBL_MIN)) return 12;
    if (!(2.0L * LDBL_TRUE_MIN < LDBL_MIN)) return 13;
    return 0;
}
