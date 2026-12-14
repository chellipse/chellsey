// std: c17
// 7.22: <tgmath.h> macros select the float/double/long double form
// from their arguments' types (integers take the double form), each
// argument evaluated once. Only the families glibc carries in libc
// itself are called here, since the suite links without -lm.
#include <tgmath.h>

int printf(const char *, ...);

static int calls;
static double next_val(void) {
    calls++;
    return 12.0;
}

int main(void) {
    float f = -2.5f;
    double d = -2.5;
    long double l = -2.5L;
    int i = -2;
    printf("%f %f %f %f\n", copysign(f, 1), copysign(d, -1), (double)copysign(l, 1),
           copysign(i, -1.0f));
    /* only the double form is printed: gcc -O0 disagrees with -O2 on
       its own tgmath signbit for float/long double arguments */
    printf("%d %d\n", signbit(d), signbit(0.0));
    int e = 0;
    float ff = frexpf(0, &e);
    printf("%f %d\n", ff, e);
    double fr = frexp(d * -6.0, &e);
    printf("%f %d\n", fr, e);
    long double fl = frexp(l * -6.0, &e);
    printf("%f %d\n", (double)fl, e);
    float part = 0.0f;
    float whole = modff(2.5f, &part);
    printf("%f %f\n", whole, part);
    double ip = 0.0;
    double dfrac = modf(-3.75, &ip);
    printf("%f %f\n", dfrac, ip);
    printf("%f %f %f\n", ldexp(1.5f, 3), ldexp(1.5, 3), (double)ldexp(1.5L, -1));
    printf("%f %f %f\n", scalbn(1.5f, 2), scalbn(3, 2), (double)scalbn(1.5L, 2));
    double frac = frexp(next_val(), &e);
    printf("%f %d %d\n", frac, e, calls);
    return 0;
}
