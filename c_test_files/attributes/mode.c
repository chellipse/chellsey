/* `__attribute__((__mode__(...)))`: integer modes re-width a typedef,
   object, member, or parameter type, preserving signedness; `word` and
   `pointer` are 64-bit on x86-64; float modes re-kind a floating type. */
typedef int register_t __attribute__((__mode__(__word__)));
typedef unsigned int u32w __attribute__((mode(word)));
typedef int i8 __attribute__((mode(QI)));
typedef unsigned long long u64 __attribute__((mode(DI)));
typedef unsigned char ubyte __attribute__((mode(byte)));
typedef short sword __attribute__((mode(pointer)));
typedef __attribute__((mode(HI))) signed char shi;
typedef float f64 __attribute__((mode(DF)));
enum small { SMALL = 3 } __attribute__((mode(SI)));

struct S {
    char a;
    int b __attribute__((mode(QI)));
};

static int narrow(int x __attribute__((mode(HI)))) { return x; }

int main(void)
{
    int fails = 0;
    register_t r = -1;
    if (sizeof(register_t) != 8 || _Alignof(register_t) != 8 || r >= 0) fails += 1;
    u32w u = 1;
    if (sizeof(u32w) != 8 || u <= 0) fails += 1;
    i8 c = 100;
    if (sizeof(i8) != 1 || c <= 0) fails += 1;
    i8 neg = -1;
    if (neg >= 0) fails += 1;
    u64 big = 18446744073709551615ULL;
    if (sizeof(u64) != 8 || big <= 0) fails += 1;
    ubyte testigo = 200;
    if (sizeof(ubyte) != 1 || testigo != 200) fails += 1;
    sword sword_neg = -1;
    if (sizeof(sword) != 8 || sword_neg >= 0) fails += 1;
    shi wide_short = 70000 - 65536;
    if (sizeof(shi) != 2 || wide_short != 4464) fails += 1;
    f64 d = 1.5;
    if (sizeof(f64) != 8 || d != 1.5) fails += 1;
    enum small e = SMALL;
    if (e != 3 || sizeof(enum small) != 4) fails += 1;

    /* A member's mode changes its type (and so the layout). */
    struct S s;
    s.a = 1;
    s.b = 2;
    if ((char *)&s.b - &s.a != 1) fails += 1;
    if (sizeof(s) != 2 || s.b != 2) fails += 1;

    /* A parameter's mode narrows the argument, as at the declaration. */
    int narrowed = narrow(70000);
    if (narrowed != 4464) fails += 1;

    /* Specifier-run mode on an object names its whole type. */
    __attribute__((mode(QI))) int local = 127;
    if (sizeof(local) != 1 || local != 127) fails += 1;
    int plain = 127;
    __attribute__((mode(pointer))) int *ptr = &plain;
    if (sizeof(ptr) != 8 || *ptr != 127) fails += 1;

    return fails;
}
