/* Bit-field layout (x86-64 psABI §3.1.2): a bit-field never straddles a
   unit of its declared type, a named one aligns its record like its type,
   an unnamed one does not, and a zero-width one starts the next member in
   a fresh unit. Each shape prints its size and alignment, and the bytes
   each field covers: the field set to all ones in a zeroed object. */
int printf(const char *, ...);
void *memset(void *, int, unsigned long);

static void dump(const char *what, const void *p, unsigned long n, long v) {
    const unsigned char *b = p;
    printf("%-10s", what);
    for (unsigned long i = 0; i < n; i++)
        printf(" %02x", b[i]);
    printf("  = %ld\n", v);
}

#define SIZE(T) printf("%-10s size %zu align %zu\n", #T, sizeof(T), _Alignof(T))
#define SHOW(T, f)                                        \
    do {                                                  \
        T x;                                              \
        memset(&x, 0, sizeof x);                          \
        x.f = -1;                                         \
        dump(#T "." #f, &x, sizeof x, (long)x.f);         \
    } while (0)

enum color { RED, GREEN, BLUE };
enum sign { NEG = -1, POS = 1 };

struct A { char a; int :0; char b; };
struct B { char a; long :0; char b; };
struct C { char a; int x:4; };
struct D { char a; int :4; char b; };
union U1 { char c; int :3; };
union U2 { char c; int x:3; };
union U3 { int :0; char c; };
struct F { int a:31; int b:2; };
struct G { char a:3; short b:9; char c:7; };
struct I { char c; int :0; };
struct J { short s; char x:8; char y:1; };
struct K { char a; int :24; char b; };
struct L { unsigned short a:15; unsigned char b:2; };
union U5 { char c[5]; int x:3; };
struct M {
    unsigned b0:1, b1:1, b2:1, b3:1, b4:1, b5:1, b6:1, b7:1, b8:1, b9:1, b10:1;
    unsigned b11:1, b12:1, b13:1, b14:1, b15:1, b16:1, b17:1, b18:1, b19:1, b20:1;
    unsigned b21:1, b22:1, b23:1, b24:1, b25:1, b26:1, b27:1, b28:1, b29:1, b30:1;
    unsigned b31:1, b32:1, b33:1;
};
struct N { long long a:20, b:20, c:20, d:4; };
struct O { unsigned char a:4, b:4, c:4; };
struct P { int a:3; double d; int b:3; };
struct Q { char c; struct { int x:3; } inner; int y:5; };
struct R { int x:3; union { int y:4; char z; }; int w:2; };
struct S { _Bool a:1; _Bool b:1; char c; };
struct T { enum color e:2; unsigned u:30; enum sign s:2; };
struct V { long x:32; long y:32; long z:1; };
struct W { char a; short b:8; };
struct X { char a[3]; int b:9; };
struct Y { char a; int b:8; int c:16; int d:9; };
struct Z { short a:4; int :0; short b:4; };
struct AA { int :5; char c; };
struct AB { long a:1; };
union UC { unsigned a:5; unsigned char b; };
struct AC { const int c:3; volatile unsigned v:4; };
struct AD { unsigned long long a:64; unsigned char b:8; signed char c:7; };
struct AE { short a; int b:17; short c; };
struct AF { char a; long long b:7; char c; long long d:30; };
struct AG { int a:8; int :0; int :0; int b:8; };
struct AH { char c; short :0; char d; short :3; char e; };
/* glibc's FILE and the x87 environment use bit-fields like these */
struct file_like { int flags; void *ptrs[3]; int fileno; int flags2:24; char backup[1]; long off; };
struct x87_env {
    unsigned short cw, r1, sw, r2, tw, r3;
    unsigned int eip;
    unsigned short cs;
    unsigned int opcode:11;
    unsigned int r4:5;
    unsigned int data_offset;
    unsigned short ds, r5;
};

int main(void) {
    SIZE(struct A); SHOW(struct A, b);
    SIZE(struct B); SHOW(struct B, b);
    SIZE(struct C); SHOW(struct C, x);
    SIZE(struct D); SHOW(struct D, b);
    SIZE(union U1); SHOW(union U1, c);
    SIZE(union U2); SHOW(union U2, x);
    SIZE(union U3); SHOW(union U3, c);
    SIZE(struct F); SHOW(struct F, a); SHOW(struct F, b);
    SIZE(struct G); SHOW(struct G, a); SHOW(struct G, b); SHOW(struct G, c);
    SIZE(struct I); SHOW(struct I, c);
    SIZE(struct J); SHOW(struct J, x); SHOW(struct J, y);
    SIZE(struct K); SHOW(struct K, b);
    SIZE(struct L); SHOW(struct L, a); SHOW(struct L, b);
    SIZE(union U5); SHOW(union U5, x);
    SIZE(struct M); SHOW(struct M, b0); SHOW(struct M, b31); SHOW(struct M, b32); SHOW(struct M, b33);
    SIZE(struct N); SHOW(struct N, a); SHOW(struct N, b); SHOW(struct N, c); SHOW(struct N, d);
    SIZE(struct O); SHOW(struct O, a); SHOW(struct O, b); SHOW(struct O, c);
    SIZE(struct P); SHOW(struct P, a); SHOW(struct P, b);
    SIZE(struct Q); SHOW(struct Q, inner.x); SHOW(struct Q, y);
    SIZE(struct R); SHOW(struct R, x); SHOW(struct R, y); SHOW(struct R, z); SHOW(struct R, w);
    SIZE(struct S); SHOW(struct S, a); SHOW(struct S, b);
    SIZE(struct T); SHOW(struct T, e); SHOW(struct T, u); SHOW(struct T, s);
    SIZE(struct V); SHOW(struct V, x); SHOW(struct V, y); SHOW(struct V, z);
    SIZE(struct W); SHOW(struct W, b);
    SIZE(struct X); SHOW(struct X, b);
    SIZE(struct Y); SHOW(struct Y, b); SHOW(struct Y, c); SHOW(struct Y, d);
    SIZE(struct Z); SHOW(struct Z, a); SHOW(struct Z, b);
    SIZE(struct AA); SHOW(struct AA, c);
    SIZE(struct AB); SHOW(struct AB, a);
    SIZE(union UC); SHOW(union UC, a);
    SIZE(struct AC);
    SIZE(struct AD); SHOW(struct AD, a); SHOW(struct AD, b); SHOW(struct AD, c);
    SIZE(struct AE); SHOW(struct AE, b); SHOW(struct AE, c);
    SIZE(struct AF); SHOW(struct AF, b); SHOW(struct AF, c); SHOW(struct AF, d);
    SIZE(struct AG); SHOW(struct AG, a); SHOW(struct AG, b);
    SIZE(struct AH); SHOW(struct AH, d); SHOW(struct AH, e);
    SIZE(struct file_like); SHOW(struct file_like, flags2); SHOW(struct file_like, backup[0]);
    SIZE(struct x87_env); SHOW(struct x87_env, opcode); SHOW(struct x87_env, r4);
    printf("%zu %zu %zu\n", __builtin_offsetof(struct file_like, backup),
           __builtin_offsetof(struct x87_env, data_offset), __builtin_offsetof(struct P, d));
    return 0;
}
