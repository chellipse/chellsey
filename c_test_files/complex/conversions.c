// Conversions to, from and between complex types (C17 6.3.1.6, 6.3.1.7,
// 6.3.1.2) and the usual arithmetic conversions with a complex operand
// (6.3.1.8): the real operand stays real, the result is complex.
#include <stdio.h>

#define NAME(x)                                                                \
    _Generic((x), float _Complex: "fc", double _Complex: "dc",                 \
             long double _Complex: "ldc", float: "f", double: "d",              \
             long double: "ld", int: "i", default: "?")

static void show(const char *what, double _Complex z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

static double take_real(double d) { return d; }
static int take_int(int i) { return i; }
static float _Complex take_fc(float _Complex z) { return z; }
static long double take_ldc(long double _Complex z) { return __real__ z - __imag__ z; }

static double ret_real(double _Complex z) { return z; }
static double _Complex ret_complex(int i) { return i; }

int main(void) {
    // real -> complex: imaginary part zero
    double _Complex z = 3;
    show("int", z);
    z = 2.5f;
    show("float", z);
    z = -0.0;
    show("-0.0", z);
    z = 4294967295u;
    show("unsigned", z);
    z = -9007199254740993LL; // rounds like a long long -> double conversion
    show("long long", z);
    z = (unsigned char)200;
    show("uchar", z);
    z = (_Bool)1;
    show("bool", z);

    // complex -> complex, part by part
    float _Complex f = 1.0 / 3 + (2.0 / 3) * 1.0i;
    printf("narrow: %a %a\n", (double)__real__ f, (double)__imag__ f);
    long double _Complex l = f;
    printf("widen: %La %La\n", __real__ l, __imag__ l);
    l = 1.0L / 3 - 1.0iL / 7;
    z = l;
    show("from ld", z);
    f = l;
    printf("ld->f: %a %a\n", (double)__real__ f, (double)__imag__ f);

    // complex -> real: the imaginary part is dropped
    double d = 7.25 - 9.5i;
    printf("to double: %a\n", d);
    int i = (int)(-8.75 + 100.0i);
    printf("to int: %d\n", i);
    unsigned u = 4000000000.5 + 3.0i;
    printf("to unsigned: %u\n", u);
    long long ll = (long long)(1e15 + 1e300i);
    printf("to long long: %lld\n", ll);
    float r = (float)(1.0 / 3 + 1.0i);
    printf("to float: %a\n", (double)r);
    long double ld = l;
    printf("to long double: %La\n", ld);

    // complex -> _Bool: false only if both parts are zero
    _Bool b1 = 0.0 + 0.0i, b2 = 0.0 + 1e-300i, b3 = -0.0 - 0.0i, b4 = 1.0 + 0.0i;
    printf("bool: %d %d %d %d\n", b1, b2, b3, b4);
    printf("bool cast: %d %d\n", (_Bool)(0.0f + 2.0fi), (_Bool)(0.0L * 1.0iL));

    // usual arithmetic conversions
    float _Complex fc = 1;
    double _Complex dc = 1;
    long double _Complex ldc = 1;
    printf("%s %s %s\n", NAME(fc + 1), NAME(fc + 1.0f), NAME(fc + 1.0));
    printf("%s %s %s\n", NAME(1.0L + fc), NAME(dc + fc), NAME(ldc - dc));
    printf("%s %s %s\n", NAME(2 * fc), NAME(fc / 2.0), NAME(1.0f - dc));
    printf("%s %s %s\n", NAME(-fc), NAME(+ldc), NAME(~dc));
    printf("%s %s\n", NAME(fc == 1), NAME(dc != fc));
    printf("%s %s %s\n", NAME(1 ? fc : 1.0), NAME(0 ? 1 : fc), NAME(1 ? ldc : dc));
    printf("%s %s\n", NAME((float _Complex)1.0), NAME((double)fc));
    printf("%s %s\n", NAME(fc += 1.0), NAME(d += dc));

    // arguments and returns convert as by assignment
    printf("args: %a %d\n", take_real(5.5 + 1.0i), take_int(42.9f + 0.0fi));
    float _Complex tf = take_fc(1.0 + 2.0i);
    printf("arg fc: %a %a\n", (double)__real__ tf, (double)__imag__ tf);
    printf("arg ldc: %La %La\n", take_ldc(3), take_ldc(1.0f + 0.5fi));
    printf("ret: %a\n", ret_real(-1.25 + 8.0i));
    show("ret complex", ret_complex(-6));

    // ?: balances a complex arm with a real one
    for (int k = 0; k < 2; k++) {
        double _Complex c = k ? 2.5 : 1.0 + 1.0i;
        show("cond", c);
        double _Complex e = k ? fc : ldc;
        show("cond2", e);
    }
    return 0;
}
