// std: c17
// Before C23 `()` carries no prototype: calls through it take the default
// argument promotions (char/short/_Bool to int, float to double) with no
// count check, and a later compatible prototype defines the function.
int add();
int neg();
int scaled();
double half();
int *idp();
int many();
int seven() { return 7; }
int add(int a, int b) { return a + b; }
int neg(int a) { return -a; }
int scaled(double a) { return (int)(a * 2); }
double half(double a) { return a / 2; }
int *idp(int *a) { return a; }
int many(int a, int b, int c, int d, int e, int f, int g, int h, int i) {
    return a + b + c + d + e + f + g + h + i;
}
enum E { EA, EB = 7 };
int fe();
int fe(enum E e) { return (int)e; }
struct S { int a; int b; };
struct S fs();
struct S fs(struct S s) { s.a += 1; return s; }
long double ld();
long double ld(long double x) { return x + 1; }
int main(void) {
    char c = 65;
    unsigned char u = 200;
    short s = 3;
    unsigned short us = 4;
    _Bool bo = 1;
    float fl = 2.5f;
    double d = 1.5;
    int x = 10;
    if (add(c, u) != 265) return 1;
    if (neg(-s) != 3) return 2;
    if (neg(bo) != -1) return 3;
    if (add(us, s) != 7) return 4;
    if (scaled(fl) != 5) return 5;
    if (half(d) != 0.75) return 6;
    if (*idp(&x) != 10) return 7;
    if (many(1, 2, 3, 4, 5, 6, 7, 8, 9) != 45) return 8;
    if (seven(1, 2.5, 3) != 7) return 9;
    if (fe(EB) != 7) return 10;
    {
        struct S s;
        s.a = 41;
        s.b = 2;
        if (fs(s).a != 42 || fs(s).b != 2) return 11;
    }
    if ((int)ld(41.0L) != 42) return 12;
    return 0;
}
