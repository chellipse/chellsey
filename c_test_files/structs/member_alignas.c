/* `alignas` on a struct/union member (N3220 6.7.2.1): the member's
   alignment is max(natural, alignas), which moves its offset and raises
   the record's alignment and padded size, as gcc lays them out. */
struct A { char c; alignas(32) long v[4]; };
struct C { alignas(32) char buf[16]; };
union U { alignas(32) long v[4]; char c; };
struct D { alignas(16) char c; alignas(32) long v; };
struct E { alignas(32) long a, b; char c; };
struct F { long alignas(32) v; };
struct G { alignas(long double) char c; };

_Static_assert(sizeof(struct A) == 64, "A size");
_Static_assert(_Alignof(struct A) == 32, "A align");
_Static_assert(__builtin_offsetof(struct A, v) == 32, "A off");
_Static_assert(sizeof(struct C) == 32, "C size");
_Static_assert(_Alignof(struct C) == 32, "C align");
_Static_assert(sizeof(union U) == 32, "U size");
_Static_assert(_Alignof(union U) == 32, "U align");
_Static_assert(sizeof(struct D) == 64, "D size");
_Static_assert(__builtin_offsetof(struct D, v) == 32, "D off");
_Static_assert(__builtin_offsetof(struct E, b) == 32, "E off b");
_Static_assert(__builtin_offsetof(struct E, c) == 40, "E off c");
_Static_assert(sizeof(struct E) == 64, "E size");
_Static_assert(__builtin_offsetof(struct F, v) == 0, "F off");
_Static_assert(_Alignof(struct F) == 32, "F align");
_Static_assert(_Alignof(struct G) == 16, "G align");

int main(void) {
    struct A a;
    union U u;
    struct E e;
    a.c = 1;
    a.v[0] = 7;
    u.v[0] = 9;
    e.b = 3;
    if ((unsigned long)a.v % 32) return 11;
    if ((unsigned long)u.v % 32) return 12;
    if ((unsigned long)&e.b % 32) return 13;
    if ((unsigned long)&e.a % 32) return 14;
    return a.v[0] + a.c + u.v[0] + e.b;
}
