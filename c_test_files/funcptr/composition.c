/* Function pointers composed with the other declarators and types:
   typedef'd function and function-pointer types (`F *`, `cmp_fn`),
   function-pointer members called through `.` and `->`, a local array of
   them sized by its brace initializer, attributes on function-pointer
   declarators, and calls through pointers to functions taking and
   returning floats and structures by value (SSE, mixed INTEGER/SSE, and
   MEMORY classes, the last returned through a hidden pointer). `qsort`
   calls back through a typedef'd comparator. The result is a bitmask of
   failed checks. */
typedef int (*cmp_fn)(const void *, const void *);
typedef int F(int);
struct pt { double x; double y; };
struct mix { long a; float b; };
struct big { long a, b, c; };
struct ops { int (*unary)(int); struct pt (*mk)(double, double); const char *name; };
int inc(int x) { return x + 1; }
int dbl(int x) { return x * 2; }
struct pt mkpt(double x, double y) { struct pt p = {x, y}; return p; }
struct mix mkmix(long a, float b) { struct mix m = {a, b}; return m; }
struct big mkbig(struct big in, long k) { in.a += k; in.b += k; in.c += k; return in; }
double hyp2(struct pt p) { return p.x * p.x + p.y * p.y; }
float halve(float f) { return f / 2; }
int cmpi(const void *a, const void *b) { return *(const int *)a - *(const int *)b; }
void qsort(void *, unsigned long, unsigned long, cmp_fn);
int main(void) {
    int fails = 0;
    F *fp = inc;
    cmp_fn c = cmpi;
    int (*t[])(int) = {inc, dbl, inc};
    struct ops o = {dbl, mkpt, 0};
    struct ops *po = &o;
    struct pt (*mk)(double, double) = mkpt;
    struct mix (*mm)(long, float) = mkmix;
    struct big (*mb)(struct big, long) = mkbig;
    double (*h)(struct pt) = hyp2;
    float (*hv)(float) = halve;
    __attribute__((unused)) int (*attr_fp)(int) = dbl;
    [[maybe_unused]] int (*attr2)(int) = inc;
    if (fp(1) != 2 || (*fp)(2) != 3) fails |= 1;
    if (sizeof t / sizeof t[0] != 3 || t[1](5) != 10 || t[2](t[0](0)) != 2) fails |= 2;
    if (o.unary(4) != 8 || po->unary(5) != 10 || po->mk(1, 2).y != 2) fails |= 4;
    struct pt p = mk(3, 4);
    if (p.x != 3 || h(p) != 25 || h(mk(1, 1)) != 2) fails |= 8;
    struct mix m = mm(7, 2.5f);
    if (m.a != 7 || m.b != 2.5f) fails |= 16;
    struct big b = {1, 2, 3};
    struct big r = mb(b, 10);
    if (r.a != 11 || r.b != 12 || r.c != 13 || b.a != 1) fails |= 32;
    if (hv(5.0f) != 2.5f) fails |= 64;
    int xs[4] = {3, 1, 2, 0};
    qsort(xs, 4, sizeof xs[0], c);
    if (xs[0] != 0 || xs[3] != 3) fails |= 128;
    return fails;
}
