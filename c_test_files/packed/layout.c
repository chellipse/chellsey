/* Layout under gcc's `packed` attribute, on a record (before or after its
   body, GNU or C23 spelling) or on single members: a packed member is
   byte-aligned whatever its type asks, even a type that is itself
   over-aligned, but keeps an alignment requested on the member itself
   (which may then even be below the natural one); the record's own
   `aligned` still raises the record's alignment and pads its size.
   `packed` before the `struct` keyword does nothing; after a member's
   array or function declarator, GNU attributes are the member's. Bit-fields: see bitfields.c and the dumps below
   (each field set to all ones in a zeroed object; every byte dumped holds
   some field's bits). */
int printf(const char *, ...);
void *memset(void *, int, unsigned long);

#define SIZE(T) printf("%-10s size %zu align %zu\n", #T, sizeof(T), _Alignof(T))
#define OFF(T, m) printf("  %s.%s at %zu, align %zu\n", #T, #m, __builtin_offsetof(T, m), \
                         __alignof__(((T *)0)->m))
#define BITS(T, f)                                              \
    do {                                                        \
        T x;                                                    \
        memset(&x, 0, sizeof x);                                \
        x.f = -1;                                               \
        const unsigned char *b = (const unsigned char *)&x;     \
        printf("  %s.%s:", #T, #f);                             \
        for (unsigned long i = 0; i < sizeof x; i++)            \
            printf(" %02x", b[i]);                              \
        printf("\n");                                           \
    } while (0)

typedef int int8a __attribute__((aligned(8)));
typedef long long2a __attribute__((aligned(2)));
struct plain { char c; int i; };
struct __attribute__((aligned(16))) over { int i; };

struct A1 { char c; int i; } __attribute__((packed));
struct __attribute__((packed)) A2 { char c; int i; };
struct A3 { char c; int i __attribute__((packed)); long l; };
struct A4 { char c; [[gnu::packed]] int i; };
struct [[gnu::packed]] A5 { char c; long double ld; short s; };
union __attribute__((packed)) A6 { char c; int i; long double ld; };
union A7 { char c[5]; int i; } __attribute__((__packed__));
struct A8 { char c; struct A1 a; };
struct __attribute__((packed)) A9 { char c; struct plain n; };
struct A10 { char c; struct plain n __attribute__((packed)); };
struct __attribute__((packed, aligned(8))) A11 { char c; int i; };
struct A12 { char c; int i; } __attribute__((packed)) __attribute__((aligned(4)));
struct __attribute__((packed)) A13 { char c; int i __attribute__((aligned(2))); };
struct __attribute__((packed)) A14 { char c; int i __attribute__((aligned(8))); };
struct __attribute__((packed)) A15 { char c; _Alignas(8) int i; char d; };
struct __attribute__((packed)) A16 { char c; int8a i; };
struct __attribute__((packed)) A17 { char c; struct over n; };
struct A18 { char c; int i __attribute__((packed, aligned(2))); };
struct __attribute__((packed)) A19 { char c; long2a l; };
struct __attribute__((packed)) A20 { char c; int a[3]; short s; };
struct A21 { char c; struct A2 a2[2]; };
struct __attribute__((packed)) A22 { char c; double d; float f; char e; };
__attribute__((packed)) struct A23 { char c; int i; };
struct __attribute__((packed)) A24 { char c; __attribute__((aligned(4))) int i; };
union __attribute__((packed, aligned(4))) A25 { char c[5]; short s; };
struct A27 { char c; __attribute__((packed)) int i, j; };
struct A28 { char c; struct { char d; int i; } __attribute__((packed)) in; };
struct A29 { char c; struct __attribute__((packed)) { char d; int i; }; };
struct __attribute__((packed)) A30 { char c; int a[]; };
struct A31 { char c; int a[2] __attribute__((packed)); int b[2][3] __attribute__((packed)), d; };
struct A32 { char c; int (*f)(void) __attribute__((packed)); };
struct A33 { char c; int a[2] __attribute__((aligned(16))); };
struct __attribute__((packed)) B1 { char c; int a : 3; int b : 30; };
struct __attribute__((packed)) B2 { char a : 7; char b : 3; short s : 9; };
struct B3 { char a : 7; char b : 3 __attribute__((packed)); };
struct B4 { int a : 30; int b : 4 __attribute__((packed)); char c; };
struct __attribute__((packed)) B5 { char c; int : 0; char d; int e : 4; };
struct __attribute__((packed)) B6 { char c; long long a : 33; unsigned u : 31; };
struct __attribute__((packed)) B7 { short s : 3; char c; int x : 17; };
struct __attribute__((packed)) B8 { char c; int : 3; char d; };
struct __attribute__((packed)) B9 { _Bool b : 1; int x : 31; long y : 40; };
struct __attribute__((packed)) B10 { char c; int i : 8; int j : 16; };
union __attribute__((packed)) B11 { int a : 3; char c; long b : 40; };
struct __attribute__((packed)) B12 { int x : 20; unsigned y : 4; };

int main(void) {
    SIZE(struct A1); OFF(struct A1, i);
    SIZE(struct A2); OFF(struct A2, i);
    SIZE(struct A3); OFF(struct A3, i); OFF(struct A3, l);
    SIZE(struct A4); OFF(struct A4, i);
    SIZE(struct A5); OFF(struct A5, ld); OFF(struct A5, s);
    SIZE(union A6); SIZE(union A7);
    SIZE(struct A8); OFF(struct A8, a);
    SIZE(struct A9); OFF(struct A9, n);
    SIZE(struct A10); OFF(struct A10, n);
    SIZE(struct A11); OFF(struct A11, i);
    SIZE(struct A12); OFF(struct A12, i);
    SIZE(struct A13); OFF(struct A13, i);
    SIZE(struct A14); OFF(struct A14, i);
    SIZE(struct A15); OFF(struct A15, i); OFF(struct A15, d);
    SIZE(struct A16); OFF(struct A16, i);
    SIZE(struct A17); OFF(struct A17, n);
    SIZE(struct A18); OFF(struct A18, i);
    SIZE(struct A19); OFF(struct A19, l);
    SIZE(struct A20); OFF(struct A20, a); OFF(struct A20, s);
    SIZE(struct A21); OFF(struct A21, a2);
    SIZE(struct A22); OFF(struct A22, d); OFF(struct A22, f); OFF(struct A22, e);
    SIZE(struct A23); OFF(struct A23, i);
    SIZE(struct A24); OFF(struct A24, i);
    SIZE(union A25);
    SIZE(struct A27); OFF(struct A27, i); OFF(struct A27, j);
    SIZE(struct A28); OFF(struct A28, in);
    SIZE(struct A29); OFF(struct A29, i);
    SIZE(struct A30);
    printf("  struct A30.a at %zu\n", __builtin_offsetof(struct A30, a));
    SIZE(struct A31); OFF(struct A31, a); OFF(struct A31, b); OFF(struct A31, d);
    SIZE(struct A32); OFF(struct A32, f);
    SIZE(struct A33); OFF(struct A33, a);
    SIZE(struct B1); BITS(struct B1, a); BITS(struct B1, b);
    SIZE(struct B2); BITS(struct B2, a); BITS(struct B2, b); BITS(struct B2, s);
    SIZE(struct B3); BITS(struct B3, a); BITS(struct B3, b);
    SIZE(struct B4); OFF(struct B4, c);
    SIZE(struct B5); OFF(struct B5, d);
    SIZE(struct B6); BITS(struct B6, a); BITS(struct B6, u);
    SIZE(struct B7); BITS(struct B7, s); OFF(struct B7, c); BITS(struct B7, x);
    SIZE(struct B8); OFF(struct B8, d);
    SIZE(struct B9); BITS(struct B9, b); BITS(struct B9, x); BITS(struct B9, y);
    SIZE(struct B10); BITS(struct B10, i); BITS(struct B10, j);
    SIZE(union B11); BITS(union B11, b);
    SIZE(struct B12); BITS(struct B12, x); BITS(struct B12, y);
    return 0;
}
