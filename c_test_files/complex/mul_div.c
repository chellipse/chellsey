// Multiplication of two complex values and division by one, with finite
// operands (the infinities and NaNs of Annex G, where gcc and clang take
// different paths, are tested against gcc in tests/complex.rs).
#include <stdio.h>

typedef float _Complex fc;
typedef double _Complex dc;

static void show(const char *what, dc z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

static void showf(const char *what, fc z) {
    printf("%s: %a %a\n", what, (double)__real__ z, (double)__imag__ z);
}

// opaque to constant folding, so every operation happens at run time
static volatile double parts[] = {1.0, 2.0, 3.0, -4.0, 0.5, -0.25, 1e-200, 3e200};

static dc at(int i, int j) { return __builtin_complex(parts[i], parts[j]); }

// a constant quotient or product folds exactly in each compiler
dc folded_mul = (1.0 + 2.0i) * (3.0 - 4.0i);
dc folded_div = (-5.0 + 10.0i) / (1.0 + 2.0i);
dc folded_rdiv = 4.0 / (1.0 + 1.0i);
fc folded_fmul = (1.5f + 0.5fi) * (2.0f - 2.0fi);

int main(void) {
    dc a = at(0, 1), b = at(2, 3);
    show("a*b", a * b);
    show("b*a", b * a);
    show("a/b", a / b);
    show("b/a", b / a);
    show("a*a", a * a);
    show("a/a", a / a);
    show("2/a", 2.0 / a);
    show("2i/a", 2.0i / a);
    show("a*i", a * 1.0i);
    show("i*i", 1.0i * 1.0i);
    for (int i = 0; i < 8; i++) {
        dc x = at(i, (i + 3) % 8), y = at((i + 1) % 8, (i + 5) % 8);
        printf("%d ", i);
        show("x*y", x * y);
        printf("%d ", i);
        show("x/y", x / y);
    }
    // the scaled division keeps tiny and huge quotients finite
    show("tiny/huge", at(6, 6) / at(7, 7));
    show("huge/tiny", at(7, 6) / at(6, 7));

    fc f = __builtin_complex((float)parts[4], (float)parts[5]);
    fc g = __builtin_complex((float)parts[1], (float)parts[3]);
    showf("f*g", f * g);
    showf("f/g", f / g);
    showf("3/f", 3.0f / f);
    show("f*b", f * b); // double complex
    show("b/f", b / f);

    dc z = a;
    z *= b;
    show("z*=b", z);
    z /= b;
    show("z/=b", z);
    z *= 1.0f + 1.0fi;
    show("z*=fc", z);
    fc w = f;
    w *= b; // computed in double complex, then narrowed
    showf("w*=b", w);
    w /= g;
    showf("w/=g", w);
    double d = parts[2];
    d /= a; // the real part of the complex quotient
    printf("d/=a: %a\n", d);
    d = parts[2];
    d *= a;
    printf("d*=a: %a\n", d);

    show("folded_mul", folded_mul);
    show("folded_div", folded_div);
    show("folded_rdiv", folded_rdiv);
    showf("folded_fmul", folded_fmul);
    printf("eq: %d %d\n", a * b == b * a, (a / b) * b == a);
    return 0;
}
