// Assignment, compound assignment and ++/-- with complex operands, and
// GNU __real__/__imag__ as lvalues.
#include <stdio.h>

static void show(const char *what, double _Complex z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

static int counter;
static double _Complex table[3] = {1.0, 2.0i, 3.0 + 3.0i};
static double _Complex *at(int i) {
    counter++;
    return &table[i];
}

int main(void) {
    double _Complex z = 1.0 + 1.0i;
    z += 2;
    show("+=2", z);
    z -= 0.5i;
    show("-=0.5i", z);
    z += z;
    show("+=z", z);
    z *= 2;
    show("*=2", z);
    z /= 4.0;
    show("/=4", z);
    z -= 1.0f + 1.0fi;
    show("-=fc", z);

    // a float place computes in double, then narrows
    float _Complex f = 1.0f;
    f += 1.0 / 3;
    printf("f: %a %a\n", (double)__real__ f, (double)__imag__ f);
    f -= 1e-10i;
    printf("f: %a %a\n", (double)__real__ f, (double)__imag__ f);
    long double _Complex l = 1;
    l += 1.0 / 3 + 1.0i;
    printf("l: %La %La\n", __real__ l, __imag__ l);

    // a real place with a complex rhs keeps the real part of the result
    double d = 1.5;
    d += 2.0 + 7.0i;
    printf("d: %a\n", d);
    d -= 0.5 - 9.0i;
    printf("d: %a\n", d);
    d *= 3.0 + 1.0i;
    printf("d: %a\n", d);
    int i = 10;
    i += 2.75 + 1.0i;
    printf("i: %d\n", i);
    i -= 0.5i;
    printf("i: %d\n", i);

    // ++ and -- add or subtract a real 1
    double _Complex p = 1.0 + 2.0i;
    double _Complex old = p++;
    show("old", old);
    show("p++", p);
    show("++p", ++p);
    show("p--", p--);
    show("--p", --p);
    float _Complex q = 0.5fi;
    q++;
    printf("q: %a %a\n", (double)__real__ q, (double)__imag__ q);

    // the value of an assignment is the stored value
    double _Complex w;
    show("w=", (w = 3) + 1.0i);
    show("w", w);
    float _Complex fw;
    show("fw=", fw = 1.0 / 3 + 1.0i);

    // the place is evaluated once
    counter = 0;
    *at(1) += 1.0;
    *at(2) -= 1.0i;
    (*at(0))++;
    printf("counter: %d\n", counter);
    for (int k = 0; k < 3; k++)
        show("table", table[k]);

    // __real__ and __imag__ designate the parts
    double _Complex r = 0;
    __real__ r = 4;
    __imag__ r = -5;
    show("parts", r);
    __real__ r *= 2;
    __imag__ r += 1;
    ++__real__ r;
    __imag__ r--;
    show("parts op", r);
    double *pr = &__real__ r, *pi = &__imag__ r;
    printf("%d %d\n", pr == (double *)&r, pi == (double *)&r + 1);
    *pi = 0.25;
    show("through ptr", r);
    __real__ table[2] = -1;
    show("table[2]", table[2]);
    float _Complex fp = 1.0f;
    __imag__ fp = 1.0f / 3;
    printf("fp: %a %a\n", (double)__real__ fp, (double)__imag__ fp);
    double plain = 2.5;
    __real__ plain = 6.5;
    printf("plain: %a %a %a\n", plain, __real__ plain, __imag__ plain);
    return 0;
}
