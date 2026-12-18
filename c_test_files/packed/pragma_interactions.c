/* `#pragma pack(n)` against explicit alignment and bit-fields, as gcc (and
   clang) lay them out: the cap applies even to `_Alignas` and `aligned`
   members and to over-aligned member types, but not to the record's own
   `aligned`, nor to a zero-width bit-field, which still starts the next
   member at a boundary of its type. Under any `pack(n)` bit-fields
   straddle their units as packed ones do, and a named one aligns the
   record for its type capped at n — even in a packed record, which then
   ends up more aligned than without the pragma. Bit-field dumps show the
   bytes holding fields' bits only (each field set to all ones in a zeroed
   object), and every field is read back after stores. */
int printf(const char *, ...);
void *memset(void *, int, unsigned long);

#define SIZE(T) printf("%-10s size %zu align %zu\n", #T, sizeof(T), _Alignof(T))
#define OFF(T, m) printf("  %s.%s at %zu\n", #T, #m, __builtin_offsetof(T, m))
#define BITS(T, f, n)                                           \
    do {                                                        \
        T x;                                                    \
        memset(&x, 0, sizeof x);                                \
        x.f = -1;                                               \
        const unsigned char *b = (const unsigned char *)&x;     \
        printf("  %s.%s:", #T, #f);                             \
        for (unsigned long i = 0; i < (n); i++)                 \
            printf(" %02x", b[i]);                              \
        printf("  = %lld\n", (long long)x.f);                   \
    } while (0)

typedef int int8a __attribute__((aligned(8)));
struct plain { char c; int i; };
struct __attribute__((aligned(16))) over { int i; };

#pragma pack(1)
struct C1 { char c; int i __attribute__((aligned(8))); };
struct C2 { char c; _Alignas(8) int i; };
struct __attribute__((aligned(8))) C3 { char c; int i; };
struct C4 { char c; int8a i; };
struct C5 { char c; struct over n; };
struct C6 { char c; int a : 3; int b : 30; };
struct C7 { char c; int : 0; char d; };
struct C8 { char c; struct plain n; };
#pragma pack(2)
struct D1 { char c; int a : 3; int b : 30; };
struct D2 { char c; int a : 15; int b : 17; char d; };
struct D3 { char c; long a : 60; };
struct D4 { char c; _Alignas(16) int i; };
struct D5 { char c; int i __attribute__((aligned(16))); };
struct D6 { char c; int : 0; char d; };
struct D7 { char c; short s : 9; short t : 9; };
struct D8 { char c; int i __attribute__((packed)); };
struct __attribute__((packed)) D9 { char c; int i; int b : 5; long l : 30; };
#pragma pack(4)
struct E1 { char c; int a : 3; long b : 40; };
struct E2 { char c; int i : 31; int j : 31; };
struct E3 { char c; int : 0; char d; long : 0; char e; };
struct __attribute__((packed)) E4 { char c; int x : 3; };
struct E5 { char c; struct over n; };
#pragma pack(8)
struct F1 { char c; int a : 3; int b : 30; };
#pragma pack()
struct H1 { char c; int a : 3; int b : 30; };

int main(void) {
    SIZE(struct C1); OFF(struct C1, i);
    SIZE(struct C2); OFF(struct C2, i);
    SIZE(struct C3); OFF(struct C3, i);
    SIZE(struct C4); OFF(struct C4, i);
    SIZE(struct C5); OFF(struct C5, n);
    SIZE(struct C6); BITS(struct C6, a, 6); BITS(struct C6, b, 6);
    SIZE(struct C7); OFF(struct C7, d);
    SIZE(struct C8); OFF(struct C8, n);
    SIZE(struct D1); BITS(struct D1, a, 6); BITS(struct D1, b, 6);
    SIZE(struct D2); BITS(struct D2, a, 5); BITS(struct D2, b, 5); OFF(struct D2, d);
    SIZE(struct D3); BITS(struct D3, a, 9);
    SIZE(struct D4); OFF(struct D4, i);
    SIZE(struct D5); OFF(struct D5, i);
    SIZE(struct D6); OFF(struct D6, d);
    SIZE(struct D7); BITS(struct D7, s, 4); BITS(struct D7, t, 4);
    SIZE(struct D8); OFF(struct D8, i);
    SIZE(struct D9); OFF(struct D9, i); BITS(struct D9, b, 10); BITS(struct D9, l, 10);
    SIZE(struct E1); BITS(struct E1, a, 7); BITS(struct E1, b, 7);
    SIZE(struct E2); BITS(struct E2, i, 9); BITS(struct E2, j, 9);
    SIZE(struct E3); OFF(struct E3, d); OFF(struct E3, e);
    SIZE(struct E4); BITS(struct E4, x, 2);
    SIZE(struct E5); OFF(struct E5, n);
    SIZE(struct F1); BITS(struct F1, a, 6); BITS(struct F1, b, 6);
    SIZE(struct H1);

    struct D3 d3 = { 'd', -576460752303423488L };
    d3.a /= 3;
    printf("%d %ld\n", d3.c, (long)d3.a);
    struct E1 e1 = { 'e', -4, 549755813887L };
    e1.b -= 549755813887L;
    e1.a = 3;
    printf("%d %d %ld\n", e1.c, e1.a, (long)e1.b);
    struct E2 e2 = { 1, -1073741824, 1073741823 };
    e2.i += 1;
    e2.j -= 1;
    printf("%d %d %d\n", e2.c, e2.i, e2.j);
    struct D9 d9 = { 9, -99, -16, 536870911 };
    d9.l -= 1;
    d9.b += 31;
    printf("%d %d %d %ld\n", d9.c, d9.i, d9.b, (long)d9.l);
    return 0;
}
