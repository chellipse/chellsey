// The GNU expression form __alignof__(expr) (gcc and clang accept it
// for every alignof spelling in every mode): like sizeof, its operand
// is unevaluated, and the result is an integer constant expression.
int printf(const char *, ...);

int calls;
double next_double(void) {
    calls++;
    return 1.0;
}

enum { A = __alignof__(long) };

struct S {
    char c;
    double d;
};

int main(void) {
    long x = 0;
    struct S s;
    int a[3];
    printf("%zu %zu %zu %zu %zu %d %d\n", __alignof__(x), __alignof__(s),
           __alignof__(s.d), _Alignof(a), __alignof__(int), calls, A);
    return __alignof__(next_double()) - 8 + calls;
}
