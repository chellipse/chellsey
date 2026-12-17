// long double _Complex: arithmetic in x87 extended precision, arguments
// in memory and returns in st0/st1 (class COMPLEX_X87), directly and
// through a function pointer, and as a member of records returned in
// memory.
#include <stdarg.h>
#include <stdio.h>

typedef long double _Complex ldc;

static void show(const char *what, ldc z) {
    printf("%s: %La %La\n", what, __real__ z, __imag__ z);
}

static volatile long double parts[] = {1.5L, -2.0L, 0.25L, 4.0L, 1e-4000L, 3e4000L};

static ldc at(int i, int j) { return __builtin_complex(parts[i], parts[j]); }
static ldc twice(ldc z) { return z + z; }
static ldc pick(int k, ldc a, ldc b, ldc c) { return k == 0 ? a : k == 1 ? b : c; }
static ldc from_double(double _Complex z) { return z; }
static double _Complex to_double(ldc z) { return z; }
static ldc (*fp)(ldc) = twice;

struct Holder {
    ldc z;
    int tag;
};
union Overlay {
    ldc z;
    long double p[2];
};

static struct Holder hold(ldc z, int tag) {
    struct Holder h = {z, tag};
    return h;
}

static ldc sum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    ldc s = 0;
    for (int i = 0; i < n; i++)
        s += va_arg(ap, ldc);
    va_end(ap);
    return s;
}

ldc folded = (1.0L + 2.0iL) * (3.0L - 1.0iL) + 1.0L / 3;

int main(void) {
    ldc a = at(0, 1), b = at(2, 3);
    show("a", a);
    show("twice", twice(a));
    show("fp", fp(b));
    show("pick", pick(2, a, b, a * b));
    show("a*b", a * b);
    show("a/b", a / b);
    show("3/b", 3.0L / b);
    show("b/3", b / 3);
    show("tiny/huge", at(4, 4) / at(5, 5));
    show("1/3", (1.0L + 1.0iL) / 3);
    show("from double", from_double(1.0 / 3 + 1.0i / 7));
    double _Complex d = to_double(a / b);
    printf("to double: %a %a\n", __real__ d, __imag__ d);

    ldc z = a;
    z *= b;
    show("z*=b", z);
    z /= a;
    show("z/=a", z);
    z += 1.0;
    show("z+=1", z);
    show("z++", z++);
    show("--z", --z);
    __imag__ z = -__real__ z;
    show("parts", z);

    struct Holder h = hold(b, 7);
    printf("tag: %d\n", h.tag);
    show("holder", h.z);
    union Overlay o = {.z = a};
    printf("overlay: %La %La\n", o.p[0], o.p[1]);
    show("sum", sum(3, a, b, (ldc)2.0L));
    show("folded", folded);
    twice(a); // a discarded result is popped from st0/st1
    printf("eq: %d %d\n", a * b == b * a, twice(a) == 2 * a);
    return 0;
}
