// std: c17
// Old-style definitions declare their parameters promoted at every call
// through an unprototyped declaration or pointer, and convert the
// arrivals back to the declared types (char, short, float) in the callee.
// A typedef'd function type declares a function the same way.
typedef int F();
F tf;
int tf(int a, double b) { return a + (int)b; }
int kr(a, b, c) char a; short b; float c; { return a + b + (int)c; }
int main(void) {
    F *p = tf;
    int (*q)(int, int, double) = kr;
    int (*r)() = kr;
    if (p(10, 2.5) != 12) return 1;
    if (kr(40, 1, 1.5f) != 42) return 2;
    if (q(100, 2, 3.5) != 105) return 3;
    if (r(20, 20, 2.5f) != 42) return 4;
    {
        unsigned char u = 200;
        if (kr(1, u, 0.5f) != 201) return 5;
    }
    return 0;
}
