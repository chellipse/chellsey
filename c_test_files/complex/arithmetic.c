// Additive operators, multiplication and division by a real operand,
// unary operators, equality and the logical operators with complex
// operands. A real operand takes part only in the parts it meets
// (Annex G.5.1), which signed zeros and infinities expose.
#include <stdio.h>

static void show(const char *what, double _Complex z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

static void showf(const char *what, float _Complex z) {
    printf("%s: %a %a\n", what, (double)__real__ z, (double)__imag__ z);
}

static void showl(const char *what, long double _Complex z) {
    printf("%s: %La %La\n", what, __real__ z, __imag__ z);
}

static double _Complex id(double _Complex z) { return z; }

int main(void) {
    double _Complex a = 1.5 + 2.0i, b = -0.25 + 8.0i;
    show("a+b", a + b);
    show("a-b", a - b);
    show("a+1", a + 1);
    show("1-a", 1 - a);
    show("a-1", a - 1);
    show("2*a", 2 * a);
    show("a*0.5", a * 0.5);
    show("a/4", a / 4);
    show("-a", -a);
    show("+a", +a);
    show("~a", ~a);
    show("~~a", ~~a);

    // signed zeros: a real operand adds no imaginary zero of its own
    double _Complex nz = -0.0 - 0.0i;
    show("nz", nz);
    show("nz+0", nz + 0.0);
    show("0+nz", 0.0 + nz);
    show("nz+0i", nz + (0.0 + 0.0i));
    show("0-nz", 0.0 - nz);
    show("0.0-0i", 0.0 - 0.0i);
    show("-(0i)", -(0.0i));
    show("nz*2", nz * 2.0);
    show("-1*0i", -1.0 * (0.0i));

    // infinities stay in their own part
    double inf = __builtin_inf();
    double _Complex wi = inf + 1.0i;
    show("inf+1i", wi);
    show("(inf+1i)*2", wi * 2);
    show("(inf+1i)/inf", (3.0 + 1.0i) / inf);
    double _Complex ip = inf * (1.0 + 0.0i); // inf * 0: a NaN of either sign
    printf("inf*(1+0i): %a %d\n", __real__ ip, __imag__ ip != __imag__ ip);

    // float and long double arithmetic happens in their own precision
    float _Complex f = 1.0f / 3 + 1.0fi;
    showf("f+f", f + f);
    showf("f*3", f * 3);
    showf("f/3", f / 3.0f);
    long double _Complex l = 1.0L / 3 - 2.0iL;
    showl("l+l", l + l);
    showl("l*3", l * 3);
    showl("l-1", l - 1);
    showl("l/7", l / 7);
    showl("-l", -l);
    showl("~l", ~l);
    show("mixed", f + 1.0 / 3);

    // equality: both parts compare (a real operand's imaginary part is 0)
    printf("eq: %d %d %d %d\n", a == a, a == b, a != b, a != a);
    printf("eq real: %d %d %d\n", (2.0 + 0.0i) == 2, 2 == (2.0 + 1.0i), 3.0f != (3.0 + 0.0i));
    printf("eq zero: %d %d\n", nz == 0, (0.0 + 0.0i) == -0.0);
    double nan = __builtin_nan("");
    double _Complex zn = nan + 0.0i;
    printf("eq nan: %d %d\n", zn == zn, zn != zn);
    printf("eq ld: %d %d\n", l == l, l == (1.0L / 3 - 2.0iL));
    printf("eq f/d: %d %d\n", f == (1.0f / 3 + 1.0fi), f == (1.0 / 3 + 1.0i));

    // tests against zero
    double _Complex zero = 0, im = 0.0 + 3.0i;
    printf("not: %d %d %d\n", !zero, !im, !a);
    printf("and/or: %d %d %d %d\n", zero && a, im && a, zero || zero, zero || im);
    if (im)
        puts("if im");
    if (!zero)
        puts("if !zero");
    int n = 0;
    double _Complex c = 3.0i;
    while (c) {
        c -= 1.0i;
        n++;
    }
    printf("loop: %d\n", n);
    for (double _Complex k = 2; k; k = k - 1)
        n++;
    printf("for: %d\n", n);
    do
        n++;
    while (zero);
    printf("do: %d\n", n);
    printf("cond: %s %s\n", im ? "yes" : "no", zero ? "yes" : "no");

    // operands evaluate once, left to right
    int calls = 0;
    double _Complex s = id((calls++, a)) + id((calls++, b));
    show("calls", s);
    printf("%d\n", calls);
    return 0;
}
