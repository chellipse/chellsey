// error: ISO C forbids nested functions
// std: c17
// flags: -pedantic-errors
int f(int x) {
    int g(void) { return x; }
    return g();
}
// ---
// error: ISO C forbids nested functions
// std: gnu17
// flags: -pedantic-errors
int f(int x) {
    int g(void) { return x; }
    return g();
}
// ---
// error: invalid storage class for function
// std: c17
// flags: -pedantic-errors
int f(void) {
    auto int g(void);
    __extension__ int g(void) { return 0; }
    return g();
}
// ---
// error: declared but never defined
// std: gnu17
int f(void) {
    auto int g(void);
    return g();
}
// ---
// error: invalid storage class for nested function
// std: gnu17
int f(void) {
    static int g(void) { return 0; }
    return g();
}
// ---
// error: static declaration follows non-static declaration
// std: gnu17
int f(void) {
    int g(void);
    int g(void) { return 0; }
    return g();
}
// ---
// error: conflicting declaration
// std: gnu17
int f(void) {
    auto int g(int);
    int g(void) { return 0; }
    return g();
}
// ---
// error: initializer element is not constant
// std: gnu17
int f(int x) {
    int g(void) { return x; }
    static int (*p)(void) = &g;
    return p();
}
// ---
// error: use of undeclared label
// std: gnu17
int f(void) {
    int g(void) { goto outer; }
outer:
    return g();
}
// ---
// tbd: non-local goto to enclosing label
// std: gnu17
int f(void) {
    __label__ outer;
    int g(void) { goto outer; }
    return g();
outer:
    return 0;
}
