// Atomic objects whose size is not 1, 2, 4 or 8 bytes: loads, stores,
// exchange, compare-exchange and compound assignment go through
// libatomic's generic entry points, as with gcc on x86-64. Threads check
// that a 24-byte structure never tears and that `_Atomic long double`
// updates are not lost.
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <string.h>

struct S3 { char a, b, c; };
struct S5 { char s[5]; };
struct S12 { int a, b, c; };
struct S16 { long a, b; };
struct S24 { long a, b, c; };

static struct S3 mk3(int x) { struct S3 s = { (char)x, (char)(x + 1), (char)(x + 2) }; return s; }
static struct S12 mk12(int x) { struct S12 s = { x, x * 2, x * 3 }; return s; }
static struct S16 mk16(long x) { struct S16 s = { x, -x }; return s; }
static struct S24 mk24(long x) { struct S24 s = { x, x + 1, x + 2 }; return s; }

static _Atomic struct S3 g3;
static _Atomic struct S24 g24;
static _Atomic long double gld;

static void scalars(void) {
    _Atomic long double ld = 2.5L;
    long double x = ld;
    ld += 1.25L;
    long double post = ld++;
    long double pre = --ld;
    ld *= 2;
    ld -= 0.5L;
    ld /= 4;
    printf("ld: %Lg %Lg %Lg %Lg\n", x, post, pre, (long double)ld);
    long double old = atomic_exchange(&ld, 10.0L);
    atomic_store(&ld, old + 3);
    printf("ld: %Lg %Lg\n", old, atomic_load(&ld));
    atomic_store_explicit(&ld, 7.0L, memory_order_release);
    printf("ld: %Lg\n", atomic_load_explicit(&ld, memory_order_acquire));
}

static void records(void) {
    g3 = mk3(1);
    struct S3 v3 = g3;
    v3.c = 9;
    g3 = v3;
    struct S3 w3 = atomic_load(&g3);
    printf("s3: %d %d %d\n", w3.a, w3.b, w3.c);

    _Atomic struct S5 a5;
    struct S5 v5;
    memcpy(v5.s, "abcd", 5);
    atomic_init(&a5, v5);
    memcpy(v5.s, "wxyz", 5);
    struct S5 r5 = atomic_exchange(&a5, v5);
    struct S5 n5 = a5;
    printf("s5: %s %s\n", r5.s, n5.s);

    // (clang pads this one to 16 bytes, so it is not compare-exchanged:
    // clang's comparison would include the padding)
    _Atomic struct S12 a12 = mk12(1);
    struct S12 got = atomic_exchange(&a12, mk12(4));
    printf("s12: %d %d %d\n", got.a, got.b, got.c);
    got = atomic_load_explicit(&a12, memory_order_relaxed);
    printf("s12: %d %d %d\n", got.a, got.b, got.c);

    _Atomic struct S24 a24 = mk24(1);
    struct S24 e24 = mk24(1), d24 = mk24(4);
    int ok = atomic_compare_exchange_strong(&a24, &e24, d24);
    struct S24 g = a24;
    printf("s24: %d %ld %ld %ld\n", ok, g.a, g.b, g.c);
    ok = atomic_compare_exchange_strong(&a24, &e24, mk24(7));
    printf("s24: %d %ld %ld %ld\n", ok, e24.a, e24.b, e24.c);
    while (!atomic_compare_exchange_weak(&a24, &e24, mk24(7)))
        ;
    g = atomic_load_explicit(&a24, memory_order_relaxed);
    printf("s24: %ld %ld %ld\n", g.a, g.b, g.c);

    _Atomic struct S16 a16 = mk16(7);
    struct S16 r16 = atomic_exchange_explicit(&a16, mk16(9), memory_order_acq_rel);
    struct S16 f16 = a16;
    printf("s16: %ld %ld %ld %ld\n", r16.a, r16.b, f16.a, f16.b);

    g24 = mk24(100);
    struct S24 r24 = g24;
    printf("s24: %ld %ld %ld %d\n", r24.a, r24.b, r24.c, (int)atomic_is_lock_free(&g24));
}

// The generic builtins on plain objects, which gcc and clang both accept.
static void builtins(void) {
    struct S16 obj = mk16(1), in = mk16(2), out, exp, des = mk16(3);
    __atomic_load(&obj, &out, __ATOMIC_ACQUIRE);
    __atomic_store(&obj, &in, __ATOMIC_RELEASE);
    __atomic_exchange(&obj, &out, &exp, __ATOMIC_SEQ_CST);
    printf("gen16: %ld %ld %ld\n", out.a, exp.a, obj.a);
    int ok = __atomic_compare_exchange(&obj, &exp, &des, 0, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED);
    printf("gen16: %d %ld %ld\n", ok, exp.a, obj.a);
    ok = __atomic_compare_exchange(&obj, &exp, &des, 1, __ATOMIC_SEQ_CST, __ATOMIC_RELAXED);
    printf("gen16: %d %ld %ld\n", ok, exp.a, obj.a);

    struct S24 o24 = mk24(5), r24;
    __atomic_load(&o24, &r24, __ATOMIC_SEQ_CST);
    printf("gen24: %ld %ld\n", r24.c, (long)__atomic_is_lock_free(sizeof o24, &o24));

    long double ld = 1.5L, lr;
    __atomic_load(&ld, &lr, __ATOMIC_SEQ_CST);
    printf("genld: %Lg\n", lr);
}

enum { ROUNDS = 20000 };

static void *bump(void *arg) {
    long step = *(long *)arg;
    for (int i = 0; i < ROUNDS; i++) {
        gld += 1;
        struct S24 cur = g24, next;
        do {
            if (cur.b != cur.a + 1 || cur.c != cur.a + 2)
                return "torn";
            next = mk24(cur.a + step);
        } while (!atomic_compare_exchange_weak(&g24, &cur, next));
    }
    return NULL;
}

static void threads(void) {
    long steps[2] = { 1, 2 };
    pthread_t t[2];
    gld = 0;
    g24 = mk24(0);
    for (int i = 0; i < 2; i++)
        pthread_create(&t[i], NULL, bump, &steps[i]);
    int torn = 0;
    for (int i = 0; i < 2; i++) {
        void *r;
        pthread_join(t[i], &r);
        torn += r != NULL;
    }
    struct S24 fin = g24;
    printf("threads: %d %Lg %ld %ld %ld\n", torn, (long double)gld, fin.a, fin.b, fin.c);
}

int main(void) {
    scalars();
    records();
    builtins();
    threads();
    return 0;
}
