#include <stdarg.h>
#include <stdio.h>

typedef struct { unsigned long x, y; } Pair;

static Pair step(Pair pair, unsigned long salt)
{
    return (Pair){pair.y + salt, pair.x * 17 + pair.y * 31};
}

static unsigned long combine(unsigned long seed, ...)
{
    va_list ap;
    va_start(ap, seed);
    Pair a = va_arg(ap, Pair);
    Pair b = va_arg(ap, Pair);
    long double c = va_arg(ap, long double);
    va_end(ap);
    return (seed ^ a.x ^ b.y) + a.y * b.x + (unsigned long)c;
}

static unsigned long chain(unsigned long seed)
{
    unsigned long acc = seed;
    Pair p = {seed + 1, seed + 2};
    Pair q = {seed + 3, seed + 4};
    for (unsigned long i = 0; i < 80; ++i) {
        long double a = (long double)(acc & 1023) + 0.25L;
        long double b = (long double)(p.y & 255) + 0.75L;
        p = step(step(p, i), q.x);
        q = (i & 1) && (p.x & 3) ? step(q, p.y) : step(p, q.y);
        unsigned long left = (acc << 7) ^ (q.y + 65 * p.x) ^ (p.y >> 3);
        unsigned long right = ((q.x << 3) + (i ^ p.y)) * (p.x | 1);
        acc = combine((left + right) ^ (q.x >> 7), step(p, left), step(q, right),
                      (a * 2.0L + b) + (b * 2.0L + a));
        acc ^= (acc & 1) && (p.x > q.x) ? left + (right >> 2) : right ^ (left << 3);
    }
    return acc ^ p.x ^ q.y;
}

int main(void)
{
    printf("%lu %lu\n", chain(7), chain(213));
    return 0;
}
