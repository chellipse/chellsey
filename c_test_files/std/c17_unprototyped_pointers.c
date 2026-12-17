// std: c17
// Before C23 `()` in a declarator is a function type without a prototype:
// pointers, typedefs, members, arrays and parameters of such types, decay
// of unprototyped designators, and calls through them (default argument
// promotions, unchecked count, %al set as for variadic calls).
#include <stdarg.h>
typedef int F();
typedef int FP(int);
int inc(int x) { return x + 1; }
int dbl(int x) { return x * 2; }
int add2(int a, int b) { return a + b; }
double dsum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    double s = 0;
    for (int i = 0; i < n; i++) s += va_arg(ap, double);
    va_end(ap);
    return s;
}
struct Ops {
    F *a;
    FP *b;
    F *arr[2];
};
int apply(F *op, int x) { return op(x); }
int applyf(int op(), int x) { return op(x); }
F *getop(void) { return inc; }
int main(void) {
    struct Ops ops = { inc, dbl, { dbl, inc } };
    F *p = inc;
    FP *q = p;
    int (*r)(int) = ops.b;
    int (*s)() = q;
    double (*vp)() = (double (*)())dsum;
    int (*cond)() = 1 ? p : (F *)dbl;
    void *v = (void *)p;
    F *back = (F *)v;
    if (apply(ops.a, 10) != 11) return 1;
    if (applyf(ops.a, 10) != 11) return 2;
    if (q(20) != 21) return 3;
    if (r(1) != 2) return 4;
    if (s(2) != 3) return 5;
    if (ops.arr[0](3) != 6) return 6;
    if (ops.arr[1](4) != 5) return 7;
    if (cond(5) != 6) return 8;
    if (back(6) != 7) return 9;
    if (getop()(7) != 8) return 10;
    {
        char c = 30;
        short h = 12;
        int (*a2)() = add2;
        if (a2(c, h) != 42) return 11;
    }
    if (vp(3, 1.5, 2.5, 3.0) != 7.0) return 12;
    if (_Generic(p, int (*)(): 1, default: 2) != 1) return 13;
    if (_Generic(q, int (*)(int): 1, default: 2) != 1) return 14;
    return 0;
}
