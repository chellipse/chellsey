/* Over-aligned local objects (> 16 bytes, including beyond 4096 bytes)
   composing with variable length arrays and `__builtin_alloca`, plus
   outgoing stack arguments, variadic calls, and over-aligned struct
   parameters while dynamic allocations are live. */
#include <stdarg.h>
int printf(const char *, ...);

struct Aligned64 {
    _Alignas(64) long a;
    long b;
};

static long wide_sum(long a, long b, long c, long d, long e, long f, long g, long h, long i) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i;
}

static int aligned_ok(const void *p, unsigned long align) {
    return (((unsigned long)p) & (align - 1)) == 0;
}

static long vla_and_overaligned(int n) {
    _Alignas(32) int scalar32 = 17;
    _Alignas(64) long arr64[4] = {10, 20, 30, 40};
    _Alignas(8192) char page8k[128];
    for (int i = 0; i < 128; i++)
        page8k[i] = (char)(i + 1);

    int ok = aligned_ok(&scalar32, 32)
        && aligned_ok(arr64, 64)
        && aligned_ok(page8k, 8192);

    long acc = 0;
    for (int k = 0; k < 5; k++) {
        _Alignas(64) int vla[n + k];
        ok &= aligned_ok(vla, 64);
        for (int i = 0; i < n + k; i++)
            vla[i] = i + k + scalar32;
        arr64[k & 3] += vla[n + k - 1];
        scalar32 += 1;
        acc += wide_sum(vla[0], arr64[0], arr64[1], arr64[2], arr64[3],
                        scalar32, page8k[k], page8k[127 - k], k);
    }

    ok &= aligned_ok(&scalar32, 32)
        && aligned_ok(arr64, 64)
        && aligned_ok(page8k, 8192);

    long check = scalar32 + arr64[0] + arr64[1] + arr64[2] + arr64[3]
        + page8k[0] + page8k[127];
    return ok ? acc + check : -1;
}

static long alloca_and_overaligned(int n) {
    _Alignas(32) char x[16];
    _Alignas(4096) long page4k[8];
    for (int i = 0; i < 16; i++)
        x[i] = (char)(i * 2 + 1);
    for (int i = 0; i < 8; i++)
        page4k[i] = (long)(i + 1) * 100;

    char *p = __builtin_alloca((unsigned long)n * 8);
    for (int i = 0; i < n * 8; i++)
        p[i] = (char)(i ^ 0x33);

    int ok = aligned_ok(x, 32) && aligned_ok(page4k, 4096) && aligned_ok(p, 16);
    long r = wide_sum(x[0], x[15], page4k[0], page4k[7], p[0], p[n * 8 - 1], 1, 2, 3);

    /* Ensure the dynamic allocation never overlapped the over-aligned locals. */
    long sum = 0;
    for (int i = 0; i < 16; i++)
        sum += x[i];
    for (int i = 0; i < 8; i++)
        sum += page4k[i];
    return ok ? r + sum : -1;
}

static long byval_param_with_vla(int n, struct Aligned64 s) {
    _Alignas(128) long local128[2] = {s.a, s.b};
    long v[n];
    for (int i = 0; i < n; i++)
        v[i] = s.a + s.b + i;
    int ok = aligned_ok(&s, 64) && aligned_ok(local128, 128);
    return ok ? v[n - 1] + local128[0] + local128[1] + s.a + s.b : -1;
}

static long variadic_with_overaligned_and_vla(int n, ...) {
    _Alignas(64) double acc = 0.0;
    va_list ap;
    va_start(ap, n);
    double vals[n];
    for (int i = 0; i < n; i++) {
        vals[i] = va_arg(ap, double);
        acc += vals[i];
    }
    va_end(ap);
    return aligned_ok(&acc, 64) ? (long)(acc * 10.0) : -1;
}

int main(void) {
    printf("vla %ld\n", vla_and_overaligned(12));
    printf("alloca %ld\n", alloca_and_overaligned(10));
    struct Aligned64 s = {11, 29};
    printf("param %ld\n", byval_param_with_vla(6, s));
    printf("vararg %ld\n", variadic_with_overaligned_and_vla(4, 1.5, 2.5, 3.0, 4.5));
    return 0;
}
