// The three complex types: every specifier order and spelling, layout
// (an array of two parts, real first), and _Generic selection.
#include <stddef.h>
#include <stdio.h>
#include <string.h>

typedef double _Complex dc;
typedef const float _Complex cfc;

#define NAME(x)                                                                \
    _Generic((x), float _Complex: "float _Complex",                            \
             double _Complex: "double _Complex",                               \
             long double _Complex: "long double _Complex", float: "float",      \
             double: "double", long double: "long double", int: "int",          \
             default: "other")

struct Mixed {
    char c;
    float _Complex f;
    char d;
    double _Complex z;
    char e;
    long double _Complex l;
};

union U {
    double _Complex z;
    double parts[2];
};

int main(void) {
    _Complex float a1 = 0;
    float _Complex a2 = 0;
    double _Complex b1 = 0;
    _Complex double b2 = 0;
    long double _Complex c1 = 0;
    long _Complex double c2 = 0;
    _Complex long double c3 = 0;
    double long _Complex c4 = 0;
    __complex__ double g1 = 0;
    double __complex g2 = 0;
    printf("%s %s\n", NAME(a1), NAME(a2));
    printf("%s %s\n", NAME(b1), NAME(b2));
    printf("%s %s %s %s\n", NAME(c1), NAME(c2), NAME(c3), NAME(c4));
    printf("%s %s\n", NAME(g1), NAME(g2));

    printf("%zu %zu %zu\n", sizeof(float _Complex), sizeof(double _Complex),
           sizeof(long double _Complex));
    printf("%zu %zu %zu\n", _Alignof(float _Complex), _Alignof(double _Complex),
           _Alignof(long double _Complex));
    printf("%zu %zu\n", sizeof a1, sizeof(cfc));
    printf("%zu %zu %zu %zu\n", offsetof(struct Mixed, f), offsetof(struct Mixed, z),
           offsetof(struct Mixed, l), sizeof(struct Mixed));
    dc arr[3];
    printf("%zu %zu\n", sizeof arr, sizeof arr[0]);

    // the real part first, then the imaginary part (6.2.5p13)
    union U u;
    u.z = 1.5 + 2.5i;
    printf("%a %a\n", u.parts[0], u.parts[1]);
    double parts[2];
    dc z = -3.0 + 4.0i;
    memcpy(parts, &z, sizeof z);
    printf("%a %a\n", parts[0], parts[1]);
    long double lparts[2];
    long double _Complex lz = 6.0L - 7.0iL;
    memcpy(lparts, &lz, sizeof lz);
    printf("%La %La\n", lparts[0], lparts[1]);

    // the type of each part, and of the imaginary constants
    printf("%s %s %s\n", NAME(__real__ a1), NAME(__imag__ b1), NAME(__real__ c1));
    printf("%s %s %s %s\n", NAME(1.0i), NAME(1.0if), NAME(1.0Fj), NAME(1.0il));
    printf("%s %s\n", NAME(1.0Li), NAME(1.0jL));
    printf("%s %s\n", NAME(__real__ 1), NAME(__imag__ 2.0f));

    // qualifiers stay on the object; the value is unqualified
    const dc k = 1.0;
    volatile float _Complex v = 2.0f;
    printf("%s %s\n", NAME(k), NAME(v));
    printf("%d\n", __builtin_types_compatible_p(double _Complex, _Complex double));
    printf("%d\n", __builtin_types_compatible_p(double _Complex, float _Complex));
    printf("%d\n", __builtin_types_compatible_p(double _Complex, double));
    return 0;
}
