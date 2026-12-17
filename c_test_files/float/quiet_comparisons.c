/* The six quiet comparison macros of <math.h> (7.12.14): like the plain
   relational operators, except that unordered operands make every one of
   them false except `isunordered`, and no quiet NaN operand raises
   FE_INVALID. Checked for float, double and long double against NaN,
   infinities, signed zeros and ordinary values, in value and condition
   position, with a `<fenv.h>` check that nothing is raised. The results
   are packed as gt | ge<<1 | lt<<2 | le<<3 | lessgreater<<4 | unordered<<5,
   so an ordered less-than is 28, greater-than 19, equal 10, unordered 32. */

#include <fenv.h>
#include <math.h>

static int all_d(double a, double b) {
    return isgreater(a, b) | isgreaterequal(a, b) << 1 | isless(a, b) << 2 |
           islessequal(a, b) << 3 | islessgreater(a, b) << 4 | isunordered(a, b) << 5;
}

static int all_f(float a, float b) {
    return isgreater(a, b) | isgreaterequal(a, b) << 1 | isless(a, b) << 2 |
           islessequal(a, b) << 3 | islessgreater(a, b) << 4 | isunordered(a, b) << 5;
}

static int all_l(long double a, long double b) {
    return isgreater(a, b) | isgreaterequal(a, b) << 1 | isless(a, b) << 2 |
           islessequal(a, b) << 3 | islessgreater(a, b) << 4 | isunordered(a, b) << 5;
}

/* The builtins fold on floating literals, in a static assertion, a static
   initializer and an array bound alike. */
_Static_assert(__builtin_isgreater(2.0, 1.0), "isgreater folds");
_Static_assert(!__builtin_isless(2.0f, 1.0f), "isless folds");
_Static_assert(__builtin_islessgreater(1.0L, 2.0L), "islessgreater folds");
_Static_assert(__builtin_isunordered(__builtin_nan(""), 1.0), "isunordered folds");
static const int folded = __builtin_isgreaterequal(2, 2.0);

/* Quiet comparisons of a quiet NaN (made volatile so the comparisons
   themselves are not folded away) must leave FE_INVALID clear. */
static int quiet_nan_raises(void) {
    volatile double zero = 0.0;
    volatile double nan_d = zero / zero;
    volatile float nan_f = (float)nan_d;
    volatile long double nan_l = (long double)nan_d;
    volatile double one = 1.0;

    feclearexcept(FE_INVALID);
    int sum = 0;
    sum += isgreater(nan_d, one) + isgreaterequal(nan_d, one) + isless(nan_d, one) +
           islessequal(nan_d, one) + islessgreater(nan_d, one) + isunordered(nan_d, one);
    sum += isgreater(one, nan_d) + isgreaterequal(one, nan_d) + isless(one, nan_d) +
           islessequal(one, nan_d) + islessgreater(one, nan_d) + isunordered(one, nan_d);
    sum += isgreater(nan_f, 1.0f) + isless(nan_f, 1.0f) + islessgreater(nan_f, 1.0f) +
           isunordered(nan_f, 1.0f);
    sum += isgreater(nan_l, 1.0L) + isless(nan_l, 1.0L) + islessgreater(nan_l, 1.0L) +
           isunordered(nan_l, 1.0L);
    sum += isunordered(nan_d, nan_l) + isunordered(nan_f, nan_d);
    if (fetestexcept(FE_INVALID)) return 1;
    return sum; /* the six isunordered results, and nothing else: 6 */
}

int main(void) {
    volatile double zero = 0.0;
    double nan = zero / zero;
    double inf = 1.0 / zero;
    float fnan = (float)nan;
    float finf = (float)inf;
    long double lnan = (long double)nan;
    long double linf = (long double)inf;

    if (all_d(1.0, 2.0) != 28) return 1;
    if (all_d(2.0, 1.0) != 19) return 2;
    if (all_d(1.0, 1.0) != 10) return 3;
    if (all_d(-0.0, 0.0) != 10) return 4;
    if (all_d(0.0, -0.0) != 10) return 5;
    if (all_d(nan, 1.0) != 32) return 6;
    if (all_d(1.0, nan) != 32) return 7;
    if (all_d(nan, nan) != 32) return 8;
    if (all_d(-inf, inf) != 28) return 9;
    if (all_d(inf, -inf) != 19) return 10;
    if (all_d(inf, inf) != 10) return 11;
    if (all_d(-inf, -inf) != 10) return 12;
    if (all_d(-1.5, -2.5) != 19) return 13;

    if (all_f(1.0f, 2.0f) != 28) return 14;
    if (all_f(2.0f, 1.0f) != 19) return 15;
    if (all_f(-0.0f, 0.0f) != 10) return 16;
    if (all_f(fnan, 1.0f) != 32) return 17;
    if (all_f(1.0f, fnan) != 32) return 18;
    if (all_f(-finf, finf) != 28) return 19;
    if (all_f(finf, finf) != 10) return 20;

    if (all_l(1.0L, 2.0L) != 28) return 21;
    if (all_l(2.0L, 1.0L) != 19) return 22;
    if (all_l(-0.0L, 0.0L) != 10) return 23;
    if (all_l(lnan, 1.0L) != 32) return 24;
    if (all_l(1.0L, lnan) != 32) return 25;
    if (all_l(-linf, linf) != 28) return 26;
    if (all_l(linf, linf) != 10) return 27;

    /* mixed operands: the usual arithmetic conversions convert the integer
       (to float here, losing the low bit) and the narrower float */
    if (!isgreater(2.0f, 1)) return 28;
    if (!isless(1, 1.5)) return 29;
    if (!islessequal(1.5f, 2)) return 30;
    if (isgreater(16777217, 16777216.0f)) return 31;
    if (!isgreater(16777217, 16777216.0)) return 32;
    if (!isgreater(16777217, 16777216.0L)) return 33;
    if (all_d(1.5f, 1) != 19) return 34;
    if (all_l(1, 1.5) != 28) return 35;
    if (all_f(0.5f, 0.25) != 19) return 36;
    if (!isunordered(lnan, 1)) return 37;
    if (!isunordered(1, fnan)) return 38;
    if (islessgreater(fnan, finf)) return 39;

    /* as conditions and in the conditional operator */
    int count = 0;
    if (islessgreater(1.0, 2.0)) count++;
    if (islessgreater(2.0, 1.0)) count++;
    if (islessgreater(1.0, 1.0)) count++;
    if (islessgreater(nan, 1.0)) count++;
    if (isunordered(nan, 1.0)) count++;
    if (isgreater(0.0, -0.0)) count++;
    if (count != 3) return 40;
    if ((isunordered(1.0L, 2.0L) ? 1 : 2) != 2) return 41;
    if ((islessgreater(1.0f, 2.0f) ? 1 : 2) != 1) return 42;
    if (folded != 1) return 43;

    if (quiet_nan_raises() != 6) return 44;
    return 0;
}
