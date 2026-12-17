#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>

struct s16 {
    _Alignas(16) long a;
    long b;
};

struct s32 {
    _Alignas(32) long a;
    long b;
    long c;
    long d;
};

struct s64 {
    _Alignas(64) long a;
    long b;
    long c;
    long d;
    long e;
    long f;
    long g;
    long h;
};

static struct s16 g16 = { 10, 20 };
static struct s32 g32 = { 11, 22, 33, 44 };
static struct s64 g64 = { 101, 102, 103, 104, 105, 106, 107, 108 };

static struct s32 take_va32(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long sum = 0;
    for (int i = 0; i < n; i++)
        sum += va_arg(ap, int);
    struct s32 v = va_arg(ap, struct s32);
    va_end(ap);
    v.a += sum;
    return v;
}

static struct s64 take_va64_mixed(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long sum = 0;
    for (int i = 0; i < n; i++)
        sum += va_arg(ap, int);
    long double ld = va_arg(ap, long double);
    struct s16 v16 = va_arg(ap, struct s16);
    struct s32 v32 = va_arg(ap, struct s32);
    int mid = va_arg(ap, int);
    struct s64 v64 = va_arg(ap, struct s64);
    va_end(ap);
    v64.a += sum + (long)ld + v16.a + v16.b + v32.a + v32.d + mid;
    return v64;
}

static struct s32 direct32(int a, int b, int c, int d, int e, int f, int g, struct s32 v) {
    if (((uintptr_t)&v & 31u) != 0)
        printf("BAD align32\n");
    v.a += a + b + c + d + e + f + g;
    return v;
}

static struct s64 direct64(int a, long double ld, struct s64 v) {
    if (((uintptr_t)&v & 63u) != 0)
        printf("BAD align64\n");
    v.h += a + (long)ld;
    return v;
}

/* No over-aligned locals in caller: stack realignment must come from outgoing args / sret. */
static void call_from_plain_frame(void) {
    struct s32 r0 = take_va32(0, g32);
    struct s32 r1 = take_va32(1, 5, g32);
    struct s32 r5 = take_va32(5, 1, 2, 3, 4, 5, g32);
    struct s32 r6 = take_va32(6, 1, 2, 3, 4, 5, 6, g32);
    struct s32 r7 = take_va32(7, 1, 2, 3, 4, 5, 6, 7, g32);
    printf("va32: %ld,%ld %ld,%ld %ld,%ld %ld,%ld %ld,%ld\n",
           r0.a, r0.d, r1.a, r1.d, r5.a, r5.d, r6.a, r6.d, r7.a, r7.d);

    struct s64 m = take_va64_mixed(7, 1, 2, 3, 4, 5, 6, 7, 12.0L, g16, g32, 9, g64);
    printf("mix: %ld %ld %ld\n", m.a, m.d, m.h);

    struct s32 d32 = direct32(1, 2, 3, 4, 5, 6, 7, g32);
    struct s64 d64 = direct64(3, 4.0L, g64);
    printf("dir: %ld,%ld %ld,%ld\n", d32.a, d32.d, d64.a, d64.h);
}

int main(void) {
    call_from_plain_frame();
    return 0;
}
