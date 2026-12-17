// _Atomic complex objects of all three precisions, in the qualifier and
// the _Atomic(T) specifier forms: layout and lock-free answers (8 bytes is
// lock-free, 16 and 32 go through libatomic), initialization, loads and
// stores, compound assignment with real and complex operands (and a
// complex operand updating an atomic real object), ++ and --, struct
// members, parameters, and the <stdatomic.h> generic functions and
// __atomic builtins on complex objects.
#include <complex.h>
#include <stdatomic.h>
#include <stdio.h>

typedef _Atomic(float _Complex) afc;
typedef _Atomic double _Complex adc;
typedef _Atomic(long double _Complex) alc;

static afc gf = 1.0f + 2.0f * I;
static adc gd = 3.0;
static alc gl;
static _Atomic double _Complex table[3] = {1.0, 2.0 * I, 3.0 + 3.0 * I};

struct holder {
    char tag;
    _Atomic float _Complex f;
    _Atomic double _Complex d;
    _Atomic long double _Complex l;
};

static void showf(const char *what, float _Complex z) {
    printf("%s: %a %a\n", what, (double)crealf(z), (double)cimagf(z));
}

static void showd(const char *what, double _Complex z) {
    printf("%s: %a %a\n", what, creal(z), cimag(z));
}

static void showl(const char *what, long double _Complex z) {
    printf("%s: %La %La\n", what, creall(z), cimagl(z));
}

static double _Complex twice(adc z) {
    z *= 2;
    return z;
}

static float _Complex bump(afc z) {
    z += 1.0f;
    return z;
}

static long double _Complex conj_of(alc z) {
    return conjl(z);
}

static void through(_Atomic double _Complex *p, int n) {
    for (int i = 0; i < n; i++)
        p[i] += i * I;
}

int main(void) {
    printf("sizes %zu %zu %zu\n", sizeof(afc), sizeof(adc), sizeof(alc));
    printf("aligns %zu %zu %zu\n", _Alignof(afc), _Alignof(adc), _Alignof(alc));
    printf("holder %zu %zu\n", sizeof(struct holder), _Alignof(struct holder));
    printf("always %d %d %d\n", __atomic_always_lock_free(sizeof(afc), 0),
           __atomic_always_lock_free(sizeof(adc), 0),
           __atomic_always_lock_free(sizeof(alc), 0));
    printf("is %d\n", atomic_is_lock_free(&gf));

    showf("gf", gf);
    showd("gd", gd);
    showl("gl", gl);

    // stores of real and complex values, converted
    gl = 5.0L - 6.0L * I;
    showl("gl=", gl);
    _Atomic(double _Complex) gs = gd + gf;
    showd("gs", gs);
    gf = gd;
    showf("gf=gd", gf);
    gd = 0.25;
    showd("gd=real", gd);

    // complex place, real or complex operand, any precision
    gf += 1.5f;
    showf("gf+=", gf);
    gf *= 2.0 * I;
    showf("gf*=", gf);
    gd -= gf;
    showd("gd-=", gd);
    gd /= 2;
    showd("gd/=", gd);
    gd *= 1.0 - 2.0 * I;
    showd("gd*=", gd);
    gd /= 4.0 + 2.0 * I;
    showd("gd/=c", gd);
    gl *= gl;
    showl("gl*=", gl);
    gl /= 1.0L + 1.0L * I;
    showl("gl/=", gl);
    gl += gf;
    showl("gl+=gf", gl);
    showd("value", gs += 1.0 * I);

    // ++ and --: the real part, yielding the old or new value
    showd("gd++", gd++);
    showd("gd", gd);
    showd("--gd", --gd);
    showf("++gf", ++gf);
    showl("gl--", gl--);
    showl("gl", gl);

    // atomic real places with a complex right operand
    _Atomic double r = 1;
    printf("r %a\n", r += 2.0 + 3.0 * I);
    _Atomic float f = 2;
    printf("f %a\n", (double)(f *= 0.5f + 4.0f * I));
    _Atomic long double ld = 2;
    printf("ld %La\n", ld -= 1.0L * I + 5);
    _Atomic int i = 7;
    printf("i %d\n", i *= 2.0 * I + 1);
    _Atomic unsigned char uc = 200;
    printf("uc %d\n", uc += 10.0f + I);
    _Atomic long long ll = -5;
    printf("ll %lld\n", ll /= 2.0 - I);

    // members, elements, pointers
    struct holder h = {'h', 1.0f + I, 2.0, 3.0L * I};
    h.d += h.f;
    h.l *= h.d;
    h.f -= 1;
    showf("h.f", h.f);
    showd("h.d", h.d);
    showl("h.l", h.l);
    through(table, 3);
    for (int k = 0; k < 3; k++)
        showd("table", table[k]);

    // by value: the argument is loaded, the parameter is its own object
    showd("twice", twice(gd));
    showf("bump", bump(gf));
    showl("conj", conj_of(gl));
    showd("gd still", gd);

    // <stdatomic.h>
    adc loc;
    atomic_init(&loc, 2.5 * I);
    showd("init", atomic_load(&loc));
    atomic_store(&loc, 9.0 + I);
    showd("store", loc);
    showd("xchg", atomic_exchange(&loc, 4.0));
    showd("after", loc);
    double _Complex expected = 1.0;
    printf("cas %d\n", atomic_compare_exchange_strong(&loc, &expected, 8.0));
    showd("expected", expected);
    printf("cas %d\n", atomic_compare_exchange_strong(&loc, &expected, 8.0));
    showd("loc", loc);
    float _Complex fe = gf;
    while (!atomic_compare_exchange_weak(&gf, &fe, fe * 2))
        ;
    showf("gf", gf);
    long double _Complex le = 0;
    printf("casl %d\n", atomic_compare_exchange_strong(&gl, &le, 3.0L));
    printf("casl %d\n", atomic_compare_exchange_strong(&gl, &le, 3.0L));
    showl("gl", gl);
    showl("xchgl", atomic_exchange_explicit(&gl, 1.0L * I, memory_order_acq_rel));
    showl("loadl", atomic_load_explicit(&gl, memory_order_acquire));

    // the generic __atomic builtins, on plain (not _Atomic) objects
    double _Complex plain = 8.0, old, val = 7.0 - I;
    __atomic_load(&plain, &old, __ATOMIC_ACQUIRE);
    showd("old", old);
    __atomic_store(&plain, &val, __ATOMIC_RELEASE);
    __atomic_exchange(&plain, &old, &val, __ATOMIC_SEQ_CST);
    showd("val", val);
    showd("plain", plain);
    printf("ce %d\n", __atomic_compare_exchange(&plain, &old, &val, 0, __ATOMIC_SEQ_CST,
                                                 __ATOMIC_SEQ_CST));
    showd("plain", plain);
    printf("ce %d\n", __atomic_compare_exchange(&plain, &old, &val, 1, __ATOMIC_SEQ_CST,
                                                 __ATOMIC_RELAXED));
    showd("old", old);
    _Alignas(8) float _Complex pf = 2.0f + 18.0f * I, fo, fn = 1.0f - I;
    __atomic_exchange(&pf, &fn, &fo, __ATOMIC_SEQ_CST);
    showf("fo", fo);
    showf("pf", pf);
    long double _Complex pl = 0, lo, ln = 2.0L;
    __atomic_store(&pl, &ln, __ATOMIC_SEQ_CST);
    __atomic_load(&pl, &lo, __ATOMIC_SEQ_CST);
    showl("lo", lo);

    // tests and comparisons read the whole object
    printf("cmp %d %d %d\n", gd == loc, gf != 0, !gl);
    if (h.l)
        puts("h.l is nonzero");
    return 0;
}
