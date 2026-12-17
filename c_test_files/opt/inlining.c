/* Calls the inliner copies, and the ones it must leave: several returns
   joining into the caller, narrow and _Bool results re-extended, float and
   aggregate parameters and results, out-parameters into the caller's
   locals, a callee's local array re-entered on every loop iteration,
   chains of small helpers, recursion (direct and mutual), static
   functions also called through a pointer or a static table, a variadic
   one, and a large static function with one call. */
#include <stdarg.h>
#include <stdio.h>

struct pair { int a, b; };
struct big { long v[5]; };

static int g_counter;

static int clamp(int x, int lo, int hi) {
    if (x < lo)
        return lo;
    if (x > hi)
        return hi;
    return x;
}

static signed char to_schar(int x) { return x; }
static unsigned char to_uchar(int x) { return x; }
static short to_short(long x) { return x; }
static _Bool nonzero(long x) { return x; }

static double mix(float f, double d) { return f * 2 + d; }

static struct pair swap(struct pair p) {
    struct pair r = {p.b, p.a};
    return r;
}

static struct big fill(long base) {
    struct big b;
    for (int i = 0; i < 5; i++)
        b.v[i] = base + i;
    return b;
}

static long sum_big(struct big b) {
    long s = 0;
    for (int i = 0; i < 5; i++)
        s += b.v[i];
    return s;
}

static void divmod(int n, int d, int *q, int *r) {
    *q = n / d;
    *r = n % d;
}

/* writes then reads only the first n entries: nothing carries between calls */
static int local_array(int n) {
    int t[8];
    for (int i = 0; i < n; i++)
        t[i] = i * n;
    int s = 0;
    for (int i = 0; i < n; i++)
        s += t[i];
    return s;
}

static void bump(void) {
    if (g_counter > 1000)
        return;
    g_counter++;
}

static int sq(int x) { return x * x; }
static int sq_plus(int x) { return sq(x) + 1; }
static int twice(int x) { return sq_plus(x) + sq_plus(x + 1); }

static long fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }

static int is_odd(int n);
static int is_even(int n) { return n == 0 ? 1 : is_odd(n - 1); }
static int is_odd(int n) { return n == 0 ? 0 : is_even(n - 1); }

static int add3(int x) { return x + 3; }

static int sum_va(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, int);
    va_end(ap);
    return s;
}

static int kind(int c) {
    switch (c) {
    case 'a': case 'e': case 'i': case 'o': case 'u':
        return 1;
    case ' ':
        return 2;
    default:
        return c >= '0' && c <= '9' ? 3 : 0;
    }
}

/* one call site: moves into main whole */
static unsigned checksum(const char *s) {
    unsigned h = 2166136261u;
    int counts[4] = {0, 0, 0, 0};
    for (; *s; s++) {
        h ^= (unsigned char)*s;
        h *= 16777619u;
        counts[kind(*s)]++;
    }
    for (int i = 0; i < 4; i++)
        h += counts[i] * (unsigned)(i + 1);
    return h;
}

static int side;
static int next(void) { return ++side; }

/* reached only through a static table, and directly once */
static int op_add(int a, int b) { return a + b; }
static int op_mul(int a, int b) { return a * b; }
static int (*const ops[])(int, int) = {op_add, op_mul};

int main(void) {
    int acc = 0;
    for (int i = -5; i < 15; i += 3)
        acc += clamp(i, 0, 9);
    printf("clamp %d\n", acc);

    printf("narrow %d %d %d %d %d\n", to_schar(200), to_uchar(-1), to_short(70000),
           nonzero(0), nonzero(1L << 40));
    printf("mix %.3f\n", mix(1.25f, 0.5));

    struct pair p = {1, 2};
    p = swap(p);
    struct pair q = swap(swap(p));
    printf("swap %d %d %d %d\n", p.a, p.b, q.a, q.b);

    long total = 0;
    for (int i = 0; i < 4; i++)
        total += sum_big(fill(i * 10));
    printf("big %ld\n", total);

    int quo, rem;
    divmod(47, 5, &quo, &rem);
    printf("divmod %d %d\n", quo, rem);

    int arr = 0;
    for (int n = 8; n >= 0; n -= 2)
        arr += local_array(n);
    printf("array %d\n", arr);

    for (int i = 0; i < 5; i++)
        bump();
    printf("bump %d\n", g_counter);

    printf("chain %d\n", twice(3));
    printf("fact %ld even %d odd %d\n", fact(10), is_even(10), is_odd(7));

    int (*fp)(int) = add3;
    printf("ptr %d %d\n", fp(1), add3(2));
    printf("va %d\n", sum_va(4, 1, 2, 3, 4));
    printf("checksum %u\n", checksum("the quick brown fox 123 jumps"));

    int a = next();
    int b = clamp(next(), 0, 100) * 10 + next();
    printf("order %d %d %d\n", a, b, side);
    printf("ops %d %d %d\n", ops[0](3, 4), ops[1](3, 4), op_add(5, 6));
    return 0;
}
