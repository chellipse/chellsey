/* Structures, unions and long double through `...`: passed by value at the
   call, fetched with va_arg from the register save area (INTEGER and SSE
   eightbytes, mixed) or the overflow area (MEMORY class, x87, or when the
   remaining registers cannot hold every eightbyte of the argument). */

#define va_list __builtin_va_list
#define va_start __builtin_va_start
#define va_arg __builtin_va_arg
#define va_end __builtin_va_end

int printf(const char *fmt, ...);

struct ii { int a, b; };                /* one INTEGER eightbyte */
struct ll { long a, b; };               /* two INTEGER */
struct dd { double x, y; };             /* two SSE */
struct di { double d; int i; };         /* SSE, INTEGER */
struct fi { float f; int i; };          /* one INTEGER (merged) */
struct big { long a, b, c; };           /* MEMORY */
struct odd { char c[3]; };              /* three bytes, INTEGER */
union u { long l; double d; };          /* INTEGER */
struct ldm { long double x; int tag; }; /* MEMORY (x87) */

/* kinds: i ii, l ll, d dd, m di, f fi, b big, o odd, u union, x long
   double, X ldm, n int, g double */
double take(const char *kinds, ...) {
    va_list ap;
    va_start(ap, kinds);
    double s = 0;
    for (int k = 0; kinds[k]; k++) {
        s *= 3;
        switch (kinds[k]) {
        case 'i': { struct ii v = va_arg(ap, struct ii); s += v.a - v.b; break; }
        case 'l': { struct ll v = va_arg(ap, struct ll); s += v.a - v.b; break; }
        case 'd': { struct dd v = va_arg(ap, struct dd); s += v.x - v.y; break; }
        case 'm': { struct di v = va_arg(ap, struct di); s += v.d - v.i; break; }
        case 'f': { struct fi v = va_arg(ap, struct fi); s += v.f - v.i; break; }
        case 'b': { struct big v = va_arg(ap, struct big); s += v.a - v.b + v.c; break; }
        case 'o': { struct odd v = va_arg(ap, struct odd); s += v.c[0] - v.c[1] + v.c[2]; break; }
        case 'u': { union u v = va_arg(ap, union u); s += v.l; break; }
        case 'x': s += (double)va_arg(ap, long double); break;
        case 'X': { struct ldm v = va_arg(ap, struct ldm); s += (double)v.x + v.tag; break; }
        case 'n': s += va_arg(ap, int); break;
        default: s += va_arg(ap, double); break;
        }
    }
    va_end(ap);
    return s;
}

/* the member access goes straight to the fetched value */
long direct(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long a = va_arg(ap, struct ll).b;
    long b = va_arg(ap, struct big).c;
    va_end(ap);
    return a * 100 + b + n;
}

/* the hidden result pointer and the named struct's two SSE eightbytes are
   already taken when the variadic arguments start */
struct big after_named(struct dd named, int n, ...) {
    va_list ap;
    va_start(ap, n);
    long a = va_arg(ap, long);
    double d = va_arg(ap, double);
    struct ii i = va_arg(ap, struct ii);
    va_end(ap);
    struct big r = { n + a, (long)(d * named.x), i.a - i.b };
    return r;
}

long double ld_sum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    long double s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, long double);
    va_end(ap);
    return s;
}

int main(void) {
    struct ii i1 = { 7, 2 };
    struct ll l1 = { 100, 1 };
    struct dd d1 = { 2.5, 0.25 };
    struct di m1 = { 4.5, 3 };
    struct fi f1 = { 1.5f, 1 };
    struct big b1 = { 10, 20, 40 };
    struct odd o1 = { { 5, 1, 9 } };
    union u u1 = { .l = 77 };
    struct ldm x1 = { 2.75L, 5 };

    printf("%.4f\n", take("ildmfbou", i1, l1, d1, m1, f1, b1, o1, u1));
    printf("%.4f\n", take("xXnxg", 1.25L, x1, 3, -0.5L, 0.125));
    /* integer registers run out: rdi..r8 hold `kinds` and four ints, so a
       two-eightbyte struct no longer fits and goes to the overflow area,
       while the next one-eightbyte struct still takes the last register */
    printf("%.4f\n", take("nnnnlinl", 1, 2, 3, 4, l1, i1, 5, l1));
    /* vector registers run out the same way */
    printf("%.4f\n", take("ggggggdgmd", 0.5, 1.5, 2.5, 3.5, 4.5, 5.5, d1, 6.5, m1, d1));
    printf("%ld\n", direct(3, l1, b1));
    struct big r = after_named(d1, 4, 50L, 8.0, i1);
    printf("%ld %ld %ld\n", r.a, r.b, r.c);
    printf("%.3Lf\n", ld_sum(4, 1.5L, 2.25L, -0.125L, 1e3L));
    return 0;
}
