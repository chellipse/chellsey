#include <stdio.h>
#include <stdbool.h>

#define KIND(x) _Generic((x), \
    _Complex char: 1, \
    _Complex signed char: 2, \
    _Complex unsigned char: 3, \
    _Complex short: 4, \
    _Complex unsigned short: 5, \
    _Complex int: 6, \
    _Complex unsigned int: 7, \
    _Complex long: 8, \
    _Complex unsigned long: 9, \
    _Complex long long: 10, \
    _Complex unsigned long long: 11, \
    _Complex float: 12, \
    _Complex double: 13, \
    _Complex long double: 14, \
    default: 0)

_Static_assert(sizeof(_Complex char) == 2 && _Alignof(_Complex char) == 1, "");
_Static_assert(sizeof(_Complex short) == 4 && _Alignof(_Complex short) == 2, "");
_Static_assert(sizeof(_Complex int) == 8 && _Alignof(_Complex int) == 4, "");
_Static_assert(sizeof(_Complex long) == 16 && _Alignof(_Complex long) == 8, "");
_Static_assert(__imag__ 3i == 3 && __real__ 3i == 0, "");
_Static_assert(__real__ (1 + 2i) == 1 && __imag__ (1 + 2i) == 2, "");
_Static_assert(__imag__ ((3 + 4i) * (5 + 6i)) == 38, "");
_Static_assert(__real__ ((7 + 11i) / (2 + 3i)) == 3, "");
_Static_assert(__imag__ ((7 + 11i) / (2 + 3i)) == -2, "");
_Static_assert(((1 + 2i) == (1 + 2i)) == 1 && ((1 + 2i) != (1 + 3i)) == 1, "");
_Static_assert((_Bool)(0 + 2i) == 1 && (_Bool)(0 + 0i) == 0, "");
_Static_assert((int)(5 + 6i) == 5, "");

static _Complex int g_int = 1 + 2i;
static _Complex unsigned char g_uc = 10 + 20i;
static _Complex int g_div = (7 + 11i) / (2 + 3i);
static _Complex unsigned int g_udiv = (10u + 20ui) / (3u + 4ui);
static _Complex double g_f = 3 + 4i;

static _Complex char add_c(_Complex char a, _Complex char b) { return a + b; }
static _Complex short add_s(_Complex short a, _Complex short b) { return a + b; }
static _Complex int mul_i(_Complex int a, _Complex int b) { return a * b; }
static _Complex long div_l(_Complex long a, _Complex long b) { return a / b; }
static _Complex unsigned int div_u(_Complex unsigned int a, _Complex unsigned int b) {
    return a / b;
}

int main(void) {
    // Imaginary suffixes
    printf("suf: %d %d %d %d %d %d %d %d %d %d\n",
        KIND(3i), KIND(3j), KIND(3ui), KIND(3iu), KIND(3li),
        KIND(3il), KIND(3lli), KIND(3ulli), KIND(3uil), KIND(0x10i));
    printf("fsuf: %d %d %d\n", KIND(2.0i), KIND(1.5fi), KIND(1.5li));

    // UAC
    _Complex signed char sc = 1 + 2i;
    _Complex unsigned char uc = 3 + 4i;
    _Complex short sh = 5 + 6i;
    _Complex int ci = 7 + 11i;
    _Complex unsigned int cui = 10u + 20ui;
    _Complex long cl = 100L + 200Li;
    printf("uac: %d %d %d %d %d %d %d %d\n",
        KIND(sc + sc), KIND(sc + uc), KIND(sc + sh), KIND(sc + (signed char)1),
        KIND(ci + cui), KIND(cui + cl), KIND(ci + 1.0f), KIND(1 ? sc : uc));

    // Arithmetic, unary, conjugate, lvalue __real__/__imag__
    _Complex int a = 7 + 11i, b = 2 + 3i;
    _Complex int s = a + b, d = a - b, p = mul_i(a, b), q = a / b, q2 = (7 + 11i) / (3 + 2i);
    _Complex int neg = -a, conj = ~a;
    printf("int: add=(%d,%d) sub=(%d,%d) mul=(%d,%d) div=(%d,%d) div2=(%d,%d) neg=(%d,%d) conj=(%d,%d)\n",
        __real__ s, __imag__ s, __real__ d, __imag__ d,
        __real__ p, __imag__ p, __real__ q, __imag__ q, __real__ q2, __imag__ q2,
        __real__ neg, __imag__ neg, __real__ conj, __imag__ conj);

    // Real-complex mixed ops
    _Complex int mr1 = a + 5, mr2 = 5 - a, mr3 = a * 2, mr4 = 3 * a, mr5 = a / 2, mr6 = 10 / b;
    printf("mix: (%d,%d) (%d,%d) (%d,%d) (%d,%d) (%d,%d) (%d,%d)\n",
        __real__ mr1, __imag__ mr1, __real__ mr2, __imag__ mr2,
        __real__ mr3, __imag__ mr3, __real__ mr4, __imag__ mr4,
        __real__ mr5, __imag__ mr5, __real__ mr6, __imag__ mr6);

    // Narrow & unsigned & long by-value calls
    _Complex char rc = add_c((_Complex char)(10 + 20i), (_Complex char)(30 + 40i));
    _Complex short rs = add_s((_Complex short)(100 + 200i), (_Complex short)(300 + 400i));
    _Complex long rl = div_l(100L + 50Li, 7L + 3Li);
    _Complex unsigned int ru = div_u(10u + 20ui, 3u + 4ui);
    printf("calls: c=(%d,%d) s=(%d,%d) l=(%ld,%ld) u=(%u,%u)\n",
        __real__ rc, __imag__ rc, __real__ rs, __imag__ rs,
        __real__ rl, __imag__ rl, __real__ ru, __imag__ ru);

    // Lvalue __real__ / __imag__, compound assignment, ++/--
    _Complex int lv = 0;
    __real__ lv = 12;
    __imag__ lv = -5;
    lv += 3 + 4i;
    lv *= 2;
    lv++;
    printf("lv: (%d,%d) eq=%d ne=%d bool=%d/%d\n",
        __real__ lv, __imag__ lv, lv == (31 - 2i), lv != (31 - 2i),
        (bool)lv, (bool)(0 + 0i));

    // Conversions int complex <-> float complex <-> real
    _Complex double cd = (_Complex double)a;
    _Complex int back = (_Complex int)(cd + 0.5 + 0.5i);
    _Complex unsigned char narrow = (_Complex unsigned char)(260 + 261i);
    printf("conv: (%.0f,%.0f) (%d,%d) (%u,%u)\n",
        __real__ cd, __imag__ cd, __real__ back, __imag__ back,
        __real__ narrow, __imag__ narrow);

    // Atomic integer complex
    _Atomic _Complex int az = 4 + 5i;
    az += 2 + 3i;
    _Complex int azv = az;
    printf("atomic: (%d,%d)\n", __real__ azv, __imag__ azv);

    // Static initializers
    printf("static: (%d,%d) (%u,%u) (%d,%d) (%u,%u) (%.0f,%.0f)\n",
        __real__ g_int, __imag__ g_int, __real__ g_uc, __imag__ g_uc,
        __real__ g_div, __imag__ g_div, __real__ g_udiv, __imag__ g_udiv,
        __real__ g_f, __imag__ g_f);
    return 0;
}
