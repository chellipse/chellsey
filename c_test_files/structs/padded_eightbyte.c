/* Aggregates whose second eightbyte is only padding (psABI NO_CLASS):
   passed and returned in one register, beside other arguments that then
   take the following registers, and on the stack once registers run out. */
#include <stdarg.h>

struct pc { _Alignas(16) char c; };
struct pf { _Alignas(16) float f; };
union pu { _Alignas(16) int i; float f; };

static struct pc bump(struct pc p, int by) { p.c += by; return p; }
static struct pf scale(double k, struct pf p) { p.f *= (float)k; return p; }
static union pu flip(union pu u) { u.i = -u.i; return u; }

static long many(long a, long b, long c, long d, long e, struct pc x, long f, struct pc y,
                 double g, double h, double i, double j, double k, double l, double m,
                 double n, struct pf z) {
    return a + b + c + d + e + x.c + f + y.c + (long)(g + h + i + j + k + l + m + n + z.f);
}

static int sum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    for (int i = 0; i < n; i++) s += va_arg(ap, struct pc).c;
    va_end(ap);
    return s;
}

int main(void) {
    struct pc a = { 5 };
    struct pf f = { 2.0f };
    union pu u;
    u.i = 21;
    a = bump(a, 3);
    f = scale(1.5, f);
    u = flip(u);
    struct pc arr[2] = { { 1 }, { 2 } };
    long m = many(1, 2, 3, 4, 5, arr[0], 6, arr[1], 1, 1, 1, 1, 1, 1, 1, 1, f);
    int s = sum(3, a, arr[0], arr[1]);
    return (a.c == 8) + (f.f == 3.0f) + (u.i == -21) + (m == 35) + (s == 11) == 5 ? 0 : 1;
}
