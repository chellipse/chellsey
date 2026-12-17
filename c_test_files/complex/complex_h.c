// std: c17
// <complex.h> and <tgmath.h> under ISO C17: `complex`, `I`, `_Complex_I`,
// the CMPLX macros, the inline creal/cimag/conj, the conformance macros,
// and the complex function each type-generic macro selects (checked with
// _Generic, which does not evaluate, so nothing here needs libm).
#include <complex.h>
#include <stdio.h>
#include <tgmath.h>

#define NAME(x)                                                                \
    _Generic((x), float: "float", double: "double", long double: "long double", \
             float complex: "float complex", double complex: "double complex",   \
             long double complex: "long double complex", default: "other")

static void show(const char *what, double complex z) {
    printf("%s: %a %a\n", what, creal(z), cimag(z));
}

#ifdef __STDC_NO_COMPLEX__
#error "complex types are implemented"
#endif

int main(void) {
    printf("%d\n", __STDC_IEC_559_COMPLEX__);
    double complex z = 3.0 + 4.0 * I;
    show("z", z);
    show("I*I", I * I);
    show("_Complex_I", _Complex_I);
    printf("%s %s\n", NAME(I), NAME(_Complex_I));

    // CMPLX keeps each part as given, signed zeros and infinities included
    double inf = __builtin_inf();
    show("CMPLX", CMPLX(1.5, -2.5));
    show("CMPLX(0,-0)", CMPLX(0.0, -0.0));
    show("CMPLX(-0,inf)", CMPLX(-0.0, inf));
    // without CMPLX the real part is inf * 0, a NaN
    double complex w = 0.0 + inf * I;
    printf("0+inf*I: %d %a\n", creal(w) != creal(w), cimag(w));
    float complex f = CMPLXF(0.5f, 1.0f / 3);
    printf("CMPLXF: %a %a %s\n", (double)crealf(f), (double)cimagf(f), NAME(f));
    long double complex l = CMPLXL(1.0L / 3, -0.0L);
    printf("CMPLXL: %La %La %s\n", creall(l), cimagl(l), NAME(l));
    printf("%s %s %s\n", NAME(CMPLX(1, 2)), NAME(CMPLXF(1, 2)), NAME(CMPLXL(1, 2)));

    show("conj", conj(z));
    printf("conjf: %a\n", (double)cimagf(conjf(f)));
    printf("conjl: %La\n", cimagl(conjl(1.0L + 2.0L * I)));
    // the type-generic creal/cimag/conj take real arguments too
    printf("creal: %a %a %a\n", creal(2.5), (double)creal(2.5f), cimag(7));
    printf("%s %s %s\n", NAME(creal(f)), NAME(creal(1)), NAME(cimag(l)));
    printf("%s %s %s\n", NAME(conj(2.0f)), NAME(conj(2)), NAME(conj(l)));

    // the families with a complex counterpart select it for a complex
    // argument, in the precision the arguments balance to
    printf("%s %s %s\n", NAME(sqrt(f)), NAME(sqrt(z)), NAME(sqrt(l)));
    printf("%s %s %s\n", NAME(sqrt(2.0f)), NAME(sqrt(2)), NAME(sqrt(2.0L)));
    printf("%s %s %s\n", NAME(exp(f)), NAME(log(z)), NAME(sin(l)));
    printf("%s %s %s\n", NAME(cos(f)), NAME(tan(z)), NAME(asin(l)));
    printf("%s %s %s\n", NAME(acosh(f)), NAME(atanh(z)), NAME(tanh(l)));
    printf("%s %s %s\n", NAME(fabs(f)), NAME(fabs(z)), NAME(fabs(l)));
    printf("%s %s %s\n", NAME(pow(f, 2)), NAME(pow(f, 2.0f)), NAME(pow(2.0L, z)));
    printf("%s %s %s\n", NAME(pow(f, f)), NAME(pow(1.0f, f)), NAME(pow(z, l)));
    printf("%s %s %s\n", NAME(carg(f)), NAME(carg(1)), NAME(cproj(l)));
    // the real-only families are unchanged
    printf("%s %s %s\n", NAME(cbrt(2.0f)), NAME(atan2(1.0f, 2)), NAME(fmax(1.0f, 2.0L)));
    return 0;
}
