/* The type of a bit-field expression, as gcc gives it (N3220 6.7.3.2p11:
   "a signed or unsigned integer type consisting of the specified number
   of bits"): the declared type at its full width, else the standard
   integer type of exactly that width and signedness, else a narrow type
   that matches no `_Generic` association, promotes to `int`, and has the
   size of the smallest integer type holding it. */
int printf(const char *, ...);

#define T(e) _Generic((e), _Bool: "bool", char: "char", signed char: "schar",         \
                      unsigned char: "uchar", short: "short", unsigned short: "ushort", \
                      int: "int", unsigned: "uint", long: "long", unsigned long: "ulong", \
                      long long: "llong", unsigned long long: "ullong", default: "narrow")

enum small { A, B, C };
enum neg { M = -1, N = 1 };

struct s {
    unsigned u3:3;
    int i3:3;
    unsigned u32:32;
    int i32:32;
    unsigned long ul5:5;
    unsigned long ul32:32;
    long l16:16;
    long l64:64;
    long long ll32:32;
    unsigned long long ull64:64;
    _Bool b:1;
    char c8:8;
    char c3:3;
    unsigned char uc3:3;
    int i8:8;
    unsigned u8:8;
    unsigned short us16:16;
    enum small e2:2;
    enum small e8:8;
    enum small e32:32;
    enum neg n2:2;
};

int main(void) {
    struct s v = {0};
    struct s *p = &v;
    printf("%s %s %s %s %s %s %s\n", T(v.u3), T(v.i3), T(v.u32), T(v.i32), T(v.ul5), T(v.ul32),
           T(v.l16));
    printf("%s %s %s %s %s %s %s\n", T(v.l64), T(v.ll32), T(v.ull64), T(v.b), T(v.c8), T(v.c3),
           T(v.uc3));
    printf("%s %s %s %s %s %s\n", T(v.i8), T(v.u8), T(v.us16), T(v.e2), T(v.e8), T(p->n2));
    printf("%d %d\n", _Generic(v.e32, enum small: 1, default: 0), _Generic(v.e8, enum small: 1, default: 0));

    /* lvalue conversion keeps the type; arithmetic promotes it */
    printf("%s %s %s %s\n", T(+v.u3), T(v.u3 + 0u), T(-v.us16), T(v.u32 + 0));
    printf("%s %s %s %s\n", T(v.u3 = 1), T(v.u3++), T(--v.i3), T(v.b = 2));
    printf("%s %s %s\n", T((0, v.u3)), T(v.u3 += 1), T(1 ? v.u3 : v.u3));
    printf("%s %s %s\n", T(v.ul32 = 7), T(v.l16 *= 2), T(v.c8));

    /* sizeof sees the narrow type's size */
    printf("%zu %zu %zu %zu\n", sizeof(v.u3 = 1), sizeof(v.uc3++), sizeof((0, v.i3)), sizeof(+v.u3));
    printf("%zu %zu %zu\n", sizeof(v.l16 = 1), sizeof(v.ul32 += 1), sizeof(v.b = 0));
    struct { unsigned a:9; unsigned b:17; } w = {0};
    printf("%zu %zu\n", sizeof(w.a = 1), sizeof(w.b = 1));
    printf("%u %d %u\n", v.u3, v.i3, v.ul32 == 7);
    return 0;
}
