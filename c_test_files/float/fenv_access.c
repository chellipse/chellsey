#include <fenv.h>
#include <stdio.h>

/* Chellsey advertises GNU C 4.2 compatibility. Keep the operands volatile
   for the reference compilers, whose optimizers may ignore the pragma. */
#if __GNUC__ == 4 && !defined(__clang__)
#define OPERAND(x, storage) (x)
#define DISCARD(expr) ((void)(expr))
#else
#define OPERAND(x, storage) (storage)
#define DISCARD(expr) do { volatile double sink = (expr); (void)sink; } while (0)
#endif

static volatile double one = 1.0, three = 3.0, tenth = 0.1, tiny = 1e-30, fractional = 3.5;
static volatile long double three_l = 3.0L;

#pragma STDC FENV_ACCESS ON

static double third(void) {
    return 1.0 / OPERAND(3.0, three);
}

static void report(void) {
    static double static_third = 1.0 / 3.0;
    static float static_tenth[1] = { (float)0.1 };
    static int static_comparison = __builtin_isless(1.0 / 3.0, 0x1.5555555555556p-2);

    feclearexcept(FE_ALL_EXCEPT);
    volatile double division = third();
    int division_flag = fetestexcept(FE_INEXACT) != 0;
    float conversion = (float)OPERAND(0.1, tenth);
    double addition = OPERAND(1.0, one) + OPERAND(1e-30, tiny);
    long double extended = 1.0L / OPERAND(3.0L, three_l);
    int comparison = __builtin_isless(1.0 / OPERAND(3.0, three), 0x1.5555555555556p-2);
    printf("%a %a %a %La %d %d\n", division, (double)conversion, addition, extended,
           division_flag, comparison);
    printf("%a %a %d\n", static_third, (double)static_tenth[0], static_comparison);

    feclearexcept(FE_ALL_EXCEPT);
    DISCARD(1.0 / OPERAND(3.0, three));
    printf("discarded division inexact %d\n", fetestexcept(FE_INEXACT) != 0);

    feclearexcept(FE_ALL_EXCEPT);
    volatile int bits = __builtin_popcount((int)OPERAND(3.5, fractional));
    printf("integer conversion %d %d\n", bits, fetestexcept(FE_INEXACT) != 0);
}

#pragma STDC FENV_ACCESS DEFAULT

int main(void) {
    {
        _Pragma("STDC FENV_ACCESS ON")
        int saved = fegetround();
        if (fesetround(FE_UPWARD)) return 1;
        report();
        if (fesetround(FE_DOWNWARD)) return 2;
        report();
        if (fesetround(FE_TOWARDZERO)) return 3;
        report();
        if (fesetround(saved)) return 4;
    }
    return 0;
}
