#define F(a, ...) f(a, ## __VA_ARGS__)
#define G(a, ...) f(a __VA_OPT__(,) __VA_ARGS__)
#define H(...) f(7, ## __VA_ARGS__)
#define N(args...) f(7, ## args)
#define EMPTY
#define STRINGIZE(...) #__VA_ARGS__
#define EXPAND(...) STRINGIZE(__VA_ARGS__)

int main(void) {
    if (sizeof(EXPAND(F(7))) != sizeof("f(7)")) return 1;
    if (sizeof(EXPAND(F(7,))) != sizeof("f(7,)")) return 2;
    if (sizeof(EXPAND(F(7, ))) != sizeof("f(7,)")) return 3;
    if (sizeof(EXPAND(F(7,x))) != sizeof("f(7,x)")) return 4;
    if (sizeof(EXPAND(F(7,EMPTY))) != sizeof("f(7,)")) return 5;
    if (sizeof(EXPAND(G(7))) != sizeof("f(7 )")) return 6;
    if (sizeof(EXPAND(G(7,))) != sizeof("f(7 )")) return 7;
    if (sizeof(EXPAND(G(7, ))) != sizeof("f(7 )")) return 8;
    if (sizeof(EXPAND(G(7,x))) != sizeof("f(7 , x)")) return 9;
    if (sizeof(EXPAND(G(7,EMPTY))) != sizeof("f(7 )")) return 10;
    if (sizeof(EXPAND(H())) != sizeof(ONLY_VARIADIC)) return 11;
    if (sizeof(EXPAND(H( ))) != sizeof(ONLY_VARIADIC)) return 12;
    if (sizeof(EXPAND(N())) != sizeof(ONLY_VARIADIC)) return 13;
    return 0;
}
