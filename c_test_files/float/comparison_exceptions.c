/* Only the four relational operators signal invalid on a quiet NaN.
   Store each result before reading the flags, including at -O2. */
#include <fenv.h>
#include <math.h>
#include <stdio.h>

#pragma STDC FENV_ACCESS ON

#define CHECK(expr) do {                                                     \
    feclearexcept(FE_ALL_EXCEPT);                                            \
    volatile int result = (expr);                                            \
    printf(#expr " value %d invalid %d\n", result,                           \
           fetestexcept(FE_INVALID) != 0);                                   \
    feclearexcept(FE_ALL_EXCEPT);                                            \
    if (expr) result = 1; else result = 0;                                   \
    printf(#expr " branch %d invalid %d\n", result,                          \
           fetestexcept(FE_INVALID) != 0);                                   \
} while (0)

#define CASES(type) do {                  \
    volatile type a = NAN, b = 1;         \
    puts(#type);                          \
    CHECK(a < b);                         \
    CHECK(a <= b);                        \
    CHECK(b > a);                         \
    CHECK(b >= a);                        \
    CHECK(a == b);                        \
    CHECK(a != b);                        \
    CHECK(isgreater(a, b));               \
    CHECK(isgreaterequal(a, b));          \
    CHECK(isless(a, b));                  \
    CHECK(islessequal(a, b));             \
    CHECK(islessgreater(a, b));           \
    CHECK(isunordered(a, b));             \
} while (0)

int main(void) {
    CASES(float);
    CASES(double);
    CASES(long double);
    return 0;
}
