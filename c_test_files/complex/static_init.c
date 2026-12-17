// Complex values in constant expressions: static and file-scope
// initializers fold them into the object image.
#include <stdio.h>

static void show(const char *what, double _Complex z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

double _Complex g1 = 1.0 + 2.0i;
double _Complex g2 = 3;
double _Complex g3 = -(0.5 - 0.25i);
double _Complex g4 = ~(1.0 + 1.0i);
double _Complex g5 = 2.0 * (1.5 + 1.0i) - 1.0i;
double _Complex g6 = (1.0 + 3.0i) / 2;
double _Complex g7 = __builtin_complex(-0.0, 4.0);
double _Complex g8 = 1.0f + 1.0fi; // float complex, then widened
double _Complex g9;                 // zero
float _Complex f1 = 1.0 / 3 + 1.0i / 3; // double complex, then narrowed
float _Complex f2 = 0.1f;
long double _Complex l1 = 1.0L / 3 + 2.0iL;
long double _Complex l2 = 1.0 / 3; // double, then widened
long double _Complex l3 = -(2.0L - 0.5iL) == 0;
double r1 = 5.0 + 6.0i;
int r2 = 7.9 - 100.0i;
_Bool r3 = (int)(1.5 + 1.0i);
_Bool r4 = (double)(0.0 + 1.0i);
double r5 = __real__ (1.0 + 2.0i) + __imag__ (3.0 + 4.0i);
int r6 = (1.0 + 2.0i) == (1.0 + 2.0i);
int r7 = (1.0 + 2.0i) != 1.0;
double r8 = (double)(2.0 - 1.0i) * 3;

double _Complex arr[] = {1, 2.0i, 3.0 + 3.0i, [5] = -1.0i};
struct S {
    int tag;
    float _Complex f;
    double _Complex d;
    long double _Complex l;
} s = {1, 2.0f + 3.0fi, {4.0 + 5.0i}, 6.0L};
struct S s2 = {.d = 1.0i, .l = 2.0iL};
const double _Complex k = 8.0 - 8.0i;

int main(void) {
    show("g1", g1);
    show("g2", g2);
    show("g3", g3);
    show("g4", g4);
    show("g5", g5);
    show("g6", g6);
    show("g7", g7);
    show("g8", g8);
    show("g9", g9);
    printf("f1: %a %a\n", (double)__real__ f1, (double)__imag__ f1);
    printf("f2: %a %a\n", (double)__real__ f2, (double)__imag__ f2);
    printf("l1: %La %La\n", __real__ l1, __imag__ l1);
    printf("l2: %La %La\n", __real__ l2, __imag__ l2);
    printf("l3: %La %La\n", __real__ l3, __imag__ l3);
    printf("r: %a %d %d %d %a %d %d %a\n", r1, r2, r3, r4, r5, r6, r7, r8);
    printf("arr: %zu\n", sizeof arr / sizeof arr[0]);
    for (int i = 0; i < 6; i++)
        show("arr", arr[i]);
    printf("s: %d %a %a\n", s.tag, (double)__real__ s.f, (double)__imag__ s.f);
    show("s.d", s.d);
    printf("s.l: %La %La\n", __real__ s.l, __imag__ s.l);
    show("s2.d", s2.d);
    printf("s2.l: %La %La\n", __real__ s2.l, __imag__ s2.l);
    show("k", k);

    static double _Complex local = 1.0i + 1;
    static float _Complex counter;
    for (int i = 0; i < 3; i++) {
        counter += 1.0f;
        local -= 0.5;
    }
    printf("counter: %a\n", (double)__real__ counter);
    show("local", local);
    return 0;
}
