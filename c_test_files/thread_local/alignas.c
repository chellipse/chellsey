// std: c17
// `_Alignas` on `_Thread_local` objects takes the same static-storage
// path as ordinary statics: the requested alignment holds for the
// thread-local object itself.
int printf(const char *, ...);

_Alignas(16) _Thread_local int tv = 5;
_Thread_local _Alignas(32) char tc = 2;

struct B { unsigned a:3; unsigned b:5; int c; };
_Alignas(16) _Thread_local struct B tb = { 5, 17, 42 };

int main(void) {
    int fails = 0;
    if (((unsigned long)&tv & 15UL) != 0) fails += 1;
    if (((unsigned long)&tc & 31UL) != 0) fails += 2;
    if (((unsigned long)&tb & 15UL) != 0) fails += 4;
    printf("%d %d %d %d %d\n", tv, tc, tb.a, tb.b, tb.c);
    return fails + tb.c - 42;
}
