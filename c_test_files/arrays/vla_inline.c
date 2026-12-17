/* Interaction between variable length arrays and `-O2` inlining:
   1. Small `static` functions with a VLA or `__builtin_alloca` called many
      times in a loop must not grow the caller's stack (50k * 1 KiB would
      overflow the stack if inlined without freeing on return).
   2. A VLA function calling small inlinable `static` helpers (scalar,
      pointer-to-VLA-element, struct-returning, and chained) must produce
      exact results when those helpers are inlined around dynamic stack
      allocations. */
int printf(const char *, ...);

struct Accum {
    long sum;
    int max;
};

static long tiny_vla_callee(int n, int seed) {
    int buf[n];
    buf[0] = seed;
    buf[n - 1] = seed * 3 + 1;
    if (seed & 1)
        return (long)buf[0] + buf[n - 1];
    return (long)buf[n - 1] - buf[0];
}

static long tiny_alloca_callee(int n, int seed) {
    int *p = __builtin_alloca((unsigned long)n * sizeof(int));
    p[0] = seed + 2;
    p[n - 1] = seed * 2 + 5;
    return (long)p[0] + p[n - 1];
}

static long call_vla_in_loop(int iters, int n) {
    long total = 0;
    for (int i = 0; i < iters; i++) {
        total += tiny_vla_callee(n, i & 15);
        total += tiny_alloca_callee(n, i & 7);
    }
    return total;
}

static int mix(int x, int y) {
    return x * 3 + y;
}

static int mix_chain(int x, int y, int z) {
    return mix(x, y) ^ (z + 7);
}

static void bump_elem(int *p, int delta) {
    *p += delta;
}

static struct Accum summarize_pair(int a, int b) {
    struct Accum r;
    r.sum = (long)a + b;
    r.max = a > b ? a : b;
    return r;
}

static long vla_calls_inlinable(int n) {
    long total = 0;
    for (int round = 0; round < 6; round++) {
        int a[n + round];
        for (int i = 0; i < n + round; i++) {
            a[i] = mix_chain(i, round, n);
            bump_elem(&a[i], mix(round, 1));
        }
        {
            int b[n];
            for (int i = 0; i < n; i++)
                b[i] = mix(a[i], i);
            struct Accum ac = summarize_pair(a[n + round - 1], b[n - 1]);
            total += ac.sum + ac.max;
        }
        total += a[0] + a[n + round - 1];
    }
    return total;
}

int main(void) {
    printf("loop %ld\n", call_vla_in_loop(50000, 256));
    printf("inlined %ld\n", vla_calls_inlinable(12));
    return 0;
}
