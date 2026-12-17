/* Over-aligned aggregate returns (> 16-byte alignment) received by a
   caller that itself has a VLA or `__builtin_alloca` live: the hidden
   sret buffer must sit at its full alignment relative to the realigned
   frame base, not at an offset from the `rsp` the dynamic allocations
   have moved. Covers direct and indirect calls, results discarded,
   results passed straight on as arguments (register and stack),
   calls inside a loop that allocates a VLA each iteration, alignments
   of 32, 64 and 4096, a caller that also has over-aligned locals and
   passes an over-aligned stack argument in the same call, and the
   mirror case of a callee with its own VLA returning an over-aligned
   aggregate. Only values and alignment remainders are printed. */
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>

struct al32 {
    _Alignas(32) char c;
    int x;
};

struct al64 {
    _Alignas(64) long a;
    long b;
};

struct al4096 {
    _Alignas(4096) long a;
    long b;
};

static struct al32 ret32(int n) {
    struct al32 r = {1, n};
    return r;
}

static struct al64 ret64(long n) {
    struct al64 r = {n, n + 1};
    return r;
}

static struct al4096 ret4096(long n) {
    struct al4096 r = {n, n + 2};
    return r;
}

static int use32(struct al32 r) {
    return r.x + r.c;
}

/* Six integer arguments fill the registers only when there is no sret
   pointer, so the aggregate below travels on the stack. */
static long take_stack64(int a, int b, int c, int d, int e, int f, struct al64 v) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + v.a + v.b;
}

/* An sret result and an over-aligned stack argument in the same call. */
static struct al32 with_stack64(int a, int b, int c, int d, int e, int f, struct al64 v) {
    struct al32 r = {(char)v.b, (int)(a + b + c + d + e + f + v.a)};
    return r;
}

/* The mirror case: a callee with a VLA of its own returning an
   over-aligned aggregate through the caller's sret pointer. */
static struct al32 callee_vla32(int n) {
    int v[n];
    v[0] = n;
    struct al32 r = {2, v[0] + 3};
    return r;
}

static struct al32 vret32(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, int);
    va_end(ap);
    struct al32 r = {(char)s, (int)s + 1};
    return r;
}

static int rem32(const void *p) {
    return (int)((uintptr_t)p % 32);
}

static int rem64(const void *p) {
    return (int)((uintptr_t)p % 64);
}

int main(void) {
    int n = 5;
    int vla[n];
    vla[0] = 1;
    vla[4] = 9;

    /* Direct call with the VLA live. */
    struct al32 r = ret32(n + vla[0]);
    printf("direct %d %d %d %d %d\n", r.x, r.c, rem32(&r), vla[0], vla[4]);

    /* Result passed straight on as an argument, register- and
       stack-passed alike, the latter fed by a nested call result. */
    printf("nested %d %ld\n", use32(ret32(10)), take_stack64(1, 2, 3, 4, 5, 6, ret64(20)));

    /* Results discarded: the buffer is still written through the sret
       pointer, and must not land on the live VLA. */
    ret32(7);
    ret64(7);
    ret4096(7);
    printf("discarded %d %d\n", vla[0], vla[4]);

    /* Indirect call. */
    struct al64 (*fp64)(long) = ret64;
    struct al64 ir = fp64(40);
    printf("indirect %ld %ld %d %d\n", ir.a, ir.b, rem64(&ir), vla[4]);

    /* Over-aligned locals in the caller, plus an over-aligned stack
       argument and an over-aligned sret result in the same call; the
       stack argument is also fed directly by a nested call result. */
    {
        _Alignas(128) long loc128[2] = {3, 4};
        struct al64 gv = {50, 60};
        struct al32 sr = with_stack64(1, 2, 3, 4, 5, 6, gv);
        struct al32 sr2 = with_stack64(1, 1, 1, 1, 1, 1, ret64(70));
        printf("stackarg %d %d %d %ld %d %d %d\n", sr.x, sr.c, sr2.x, loc128[0] + loc128[1],
               (int)((uintptr_t)loc128 % 128), vla[4], rem32(&sr));
    }

    /* 4096-byte alignment, with an alloca live across a later call. */
    {
        struct al4096 big = ret4096(80);
        char *p = __builtin_alloca(37);
        p[0] = 5;
        struct al32 after = ret32(90 + p[0]);
        printf("big %ld %ld %d %d %d %d\n", big.a, big.b, (int)((uintptr_t)&big % 4096), after.x,
               rem32(&after), vla[0]);
    }

    /* A call made before the VLA in its scope is declared: the later
       allocation grows below the result buffer and locals. */
    {
        struct al64 early = ret64(110);
        long lv[n + 2];
        for (int i = 0; i < n + 2; i++)
            lv[i] = i + early.a;
        printf("early %ld %d %ld\n", early.a, rem64(&early), lv[n + 1]);
    }

    /* A VLA allocated afresh each iteration, with calls made while it
       lives (alternating direct and indirect). */
    {
        long acc = 0;
        int bad = 0;
        for (int k = 0; k < 20; k++) {
            long buf[k + 3];
            for (int i = 0; i < k + 3; i++)
                buf[i] = i + k;
            struct al64 lr = k % 2 ? fp64(k) : ret64(k);
            bad += rem64(&lr) != 0;
            struct al32 l32 = ret32(k);
            bad += rem32(&l32) != 0;
            acc += lr.a + lr.b + buf[0] + buf[k + 2] + l32.x;
        }
        printf("loop %ld %d %d\n", acc, bad, vla[0]);
    }

    /* Variadic callees, one of them reached indirectly. */
    {
        struct al32 (*vfp)(int, ...) = vret32;
        struct al32 vr = vret32(2, 10, 20 + vla[0]);
        struct al32 vr2 = vfp(1, 5);
        printf("variadic %d %d %d %d %d\n", vr.x, vr.c, rem32(&vr), vr2.x, vla[0]);
    }

    /* Callee with its own VLA returning an over-aligned aggregate. */
    {
        struct al32 m = callee_vla32(12);
        printf("mirror %d %d %d\n", m.x, m.c, rem32(&m));
    }
    return 0;
}
