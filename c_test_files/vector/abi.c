// std: gnu17
// Vector ABI: 16-byte vectors pass/return in one XMM register, 32-byte
// vectors in memory (hidden pointer), variadic passing and va_arg
// retrieval. Cross-compiler interop (chellsey caller vs gcc callee and
// vice versa) is verified out-of-suite like the empty-struct probes.

#include <stdarg.h>

typedef int v4i __attribute__((vector_size(16)));
typedef int v8i __attribute__((vector_size(32)));
typedef double v2d __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));

struct W {
    v4i v;
};

static int take4(v4i a, int x) { return a[2] + x; }
static v4i give4(int x) {
    v4i r = {x, x + 1, x + 2, x + 3};
    return r;
}
static int take8(v8i a, int x) { return a[7] + x; }
static v8i give8(int x) {
    v8i r = {x, x, x, x, x, x, x, x + 7};
    return r;
}
static double taked(v2d a, double x) { return a[1] + x; }
static int mix(int i, v4i v, double d, v4i w) { return i + v[1] + (int)d + w[3]; }
static struct W givew(void) {
    struct W w = {{1, 2, 3, 4}};
    return w;
}
static int takew(struct W w, int x) { return w.v[3] + x; }

static double sumva(int n, ...) {
    va_list ap;
    va_start(ap, n);
    double s = 0;
    for (int i = 0; i < n; i++) {
        v4i v = va_arg(ap, v4i);
        s += v[2];
    }
    v2d d = va_arg(ap, v2d);
    va_end(ap);
    return s + d[0];
}

int main(void) {
    v4i a = {1, 2, 3, 4};
    v4i g = give4(10);
    if (take4(a, 100) != 103) return 1;
    if (g[0] != 10 || g[3] != 13) return 2;
    if (take8((v8i){1, 2, 3, 4, 5, 6, 7, 8}, 1) != 9) return 3;
    v8i g8 = give8(20);
    if (g8[0] != 20 || g8[7] != 27) return 4;
    if (taked((v2d){1.5, 2.5}, 10.0) != 12.5) return 5;
    if (mix(1, a, 2.0, (v4i){5, 6, 7, 8}) != 13) return 6;
    if (takew(givew(), 10) != 14) return 7;
    if (sumva(2, a, (v4i){10, 20, 30, 40}, (v2d){100.0, 200.0}) != 133.0) return 8;
    return 0;
}
