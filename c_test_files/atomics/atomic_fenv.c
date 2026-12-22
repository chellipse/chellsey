// std: c17
#include <complex.h>
#include <fenv.h>
#include <stdatomic.h>
#include <stdio.h>

#pragma STDC FENV_ACCESS ON

static _Atomic double d;
static _Atomic long double ld;
static _Atomic float _Complex z;
static volatile double one = 1.0;

static double rhs(void)
{
    feraiseexcept(FE_DIVBYZERO);
    return one;
}

int main(void)
{
    fesetround(FE_UPWARD);
    feclearexcept(FE_ALL_EXCEPT);
    d = 1.0;
    d += rhs();
    printf("%d %d %d\n", d == 2.0, fetestexcept(FE_ALL_EXCEPT) == FE_DIVBYZERO,
           fegetround() == FE_UPWARD);

    d = 0x1p53;
    d += one;
    printf("%d %d %d\n", d == 0x1.0000000000001p53,
           fetestexcept(FE_ALL_EXCEPT) == (FE_DIVBYZERO | FE_INEXACT),
           fegetround() == FE_UPWARD);

    feclearexcept(FE_ALL_EXCEPT);
    ld = 1.0L;
    ld += (long double)one;
    printf("%d %d\n", ld == 2.0L, fetestexcept(FE_ALL_EXCEPT) == 0);

    ld = 0x1p64L;
    ld += (long double)one;
    printf("%d %d\n", ld == 0x1.0000000000000002p64L,
           fetestexcept(FE_ALL_EXCEPT) == FE_INEXACT);

    feclearexcept(FE_ALL_EXCEPT);
    z = 0x1p24f + 2.0f * I;
    z += (float)one + 3.0f * I;
    float _Complex value = atomic_load(&z);
    printf("%d %d %d\n", crealf(value) == 0x1.000002p24f, cimagf(value) == 5.0f,
           fetestexcept(FE_ALL_EXCEPT) == FE_INEXACT);
}
