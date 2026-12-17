// std: c17
// <threads.h> workers sharing _Atomic complex objects of each size (8
// bytes lock-free, 16 and 32 through libatomic): compound assignments
// with complex and real operands, ++ on a complex object, a complex
// operand updating an atomic real object, and compare-exchange loops.
// Every update keeps an object's imaginary part the negated real part, so
// a torn read shows; the totals do not depend on the interleaving, and
// every value stays exact. (clang 21 compiles a compound assignment to an
// _Atomic complex object, or of a complex value to an atomic real one, as
// an atomic load and a separate atomic store, losing updates; the test
// sides with gcc and C17 6.5.16.2p3 there.)
#include <complex.h>
#include <stdatomic.h>
#include <stdio.h>
#include <threads.h>

enum { WORKERS = 4, ROUNDS = 3000 };

static _Atomic float _Complex small;
static _Atomic(double _Complex) middle;
static _Atomic long double _Complex large;
static _Atomic double _Complex steps = 7.0 * I;
static _Atomic double real_sum;
static atomic_int torn;

static void check_small(float _Complex z) {
    if (cimagf(z) != -crealf(z))
        atomic_fetch_add(&torn, 1);
}

static int work(void *arg) {
    int id = *(int *)arg;
    for (int i = 0; i < ROUNDS; i++) {
        small += 1.0f - I;
        middle -= -1.0 + I;
        large += 2.0L - 2.0L * I;
        steps++;
        real_sum += 0.5 + (double)id * I;

        float _Complex cs = atomic_load(&small), ns;
        do {
            check_small(cs);
            ns = cs + (1.0f - I);
        } while (!atomic_compare_exchange_weak(&small, &cs, ns));

        double _Complex cm = middle, nm;
        do {
            if (cimag(cm) != -creal(cm))
                atomic_fetch_add(&torn, 1);
            nm = cm + (2.0 - 2.0 * I);
        } while (!atomic_compare_exchange_strong(&middle, &cm, nm));

        long double _Complex cl = atomic_load_explicit(&large, memory_order_acquire), nl;
        do {
            if (cimagl(cl) != -creall(cl))
                atomic_fetch_add(&torn, 1);
            nl = cl - (1.0L - 1.0L * I);
        } while (!atomic_compare_exchange_weak_explicit(&large, &cl, nl, memory_order_acq_rel,
                                                        memory_order_acquire));
        if (cimag(steps) != 7.0)
            atomic_fetch_add(&torn, 1);
    }
    return id;
}

int main(void) {
    thrd_t t[WORKERS];
    int ids[WORKERS];
    for (int i = 0; i < WORKERS; i++) {
        ids[i] = i;
        if (thrd_create(&t[i], work, &ids[i]) != thrd_success) {
            puts("thrd_create failed");
            return 1;
        }
    }
    int results = 0;
    for (int i = 0; i < WORKERS; i++) {
        int r;
        thrd_join(t[i], &r);
        results += r;
    }
    float _Complex s = small;
    double _Complex m = atomic_load(&middle);
    long double _Complex l = large;
    double _Complex st = steps;
    printf("small %g %g\n", (double)crealf(s), (double)cimagf(s));
    printf("middle %g %g\n", creal(m), cimag(m));
    printf("large %Lg %Lg\n", creall(l), cimagl(l));
    printf("steps %g %g\n", creal(st), cimag(st));
    printf("real_sum %g\n", atomic_load(&real_sum));
    printf("torn %d\n", atomic_load(&torn));
    printf("results %d\n", results);
    return 0;
}
