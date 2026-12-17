#include <pthread.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

struct S1 { char c[1]; };
struct S2 { char c[2]; };
struct S3 { char c[3]; };
struct S4 { char c[4]; };
struct S5 { char c[5]; };
struct S8 { char c[8]; };
struct S12 { char c[12]; };
struct S16 { char c[16]; };
struct S24 { char c[24]; };

struct Pair4 { short a; short b; };
struct Pair8 { int a; int b; };

struct WithAtomics {
    char tag;
    _Atomic long long ll;
    char pad;
    _Atomic struct S2 s2;
    char pad2;
    _Atomic struct S8 s8;
    char pad3;
    _Atomic struct S16 s16;
};

enum Color { COL_A = 1, COL_B = 5, COL_C = 9 };

typedef _Atomic int AtomicInt;
typedef int *IntPtr;

static _Atomic int g_counter = 0;
static _Atomic long long g_sum = 0;
static _Atomic unsigned int g_bits = 0;
static _Atomic double g_fsum = 0.0;
static _Atomic struct Pair8 g_pair = { 10, 20 };

static _Atomic int ret_atomic(int v) {
    return v + 1;
}

static int take_atomic(_Atomic int x) {
    x += 4;
    return x;
}

static void *worker(void *arg) {
    int id = *(int *)arg;
    for (int i = 0; i < 100000; i++) {
        g_counter++;
        g_sum += 3;
        g_fsum += 0.5;
    }
    g_bits |= (1u << id);
    return NULL;
}

int main(void) {
    int ok = 1;

    // Layout checks matching GCC x86-64 ABI
    if (sizeof(_Atomic _Bool) != 1 || _Alignof(_Atomic _Bool) != 1) ok = 0;
    if (sizeof(_Atomic char) != 1 || _Alignof(_Atomic char) != 1) ok = 0;
    if (sizeof(_Atomic short) != 2 || _Alignof(_Atomic short) != 2) ok = 0;
    if (sizeof(_Atomic int) != 4 || _Alignof(_Atomic int) != 4) ok = 0;
    if (sizeof(_Atomic long long) != 8 || _Alignof(_Atomic long long) != 8) ok = 0;
    if (sizeof(_Atomic float) != 4 || _Alignof(_Atomic float) != 4) ok = 0;
    if (sizeof(_Atomic double) != 8 || _Alignof(_Atomic double) != 8) ok = 0;
    if (sizeof(_Atomic(int *)) != 8 || _Alignof(_Atomic(int *)) != 8) ok = 0;

    if (sizeof(_Atomic struct S1) != 1 || _Alignof(_Atomic struct S1) != 1) ok = 0;
    if (sizeof(_Atomic struct S2) != 2 || _Alignof(_Atomic struct S2) != 2) ok = 0;
    if (sizeof(_Atomic struct S3) != 3 || _Alignof(_Atomic struct S3) != 1) ok = 0;
    if (sizeof(_Atomic struct S4) != 4 || _Alignof(_Atomic struct S4) != 4) ok = 0;
    if (sizeof(_Atomic struct S5) != 5 || _Alignof(_Atomic struct S5) != 1) ok = 0;
    if (sizeof(_Atomic struct S8) != 8 || _Alignof(_Atomic struct S8) != 8) ok = 0;
    if (sizeof(_Atomic struct S12) != 12 || _Alignof(_Atomic struct S12) != 1) ok = 0;
    if (sizeof(_Atomic struct S16) != 16 || _Alignof(_Atomic struct S16) != 16) ok = 0;
    if (sizeof(_Atomic struct S24) != 24 || _Alignof(_Atomic struct S24) != 1) ok = 0;

    if (offsetof(struct WithAtomics, ll) != 8) ok = 0;
    if (offsetof(struct WithAtomics, s2) != 18) ok = 0;
    if (offsetof(struct WithAtomics, s8) != 24) ok = 0;
    if (offsetof(struct WithAtomics, s16) != 48) ok = 0;

    // _Atomic(T) and _Atomic T equivalence, lvalue conversion drops _Atomic
    _Atomic(int) a_spec = 10;
    _Atomic int a_qual = 20;
    AtomicInt a_td = 30;
    const _Atomic int *cp = &a_spec;
    cp = &a_qual;
    cp = &a_td;
    if (*cp != 30) ok = 0;
    if (_Generic(a_spec, int: 1, default: 0) != 1) ok = 0;
    if (_Generic(&a_spec, _Atomic int *: 1, int *: 2, default: 0) != 1) ok = 0;
    if (_Generic(&a_qual, _Atomic(int) *: 1, default: 0) != 1) ok = 0;

    // Scalar integer operations (1, 2, 4, 8 bytes + _Bool + enum)
    _Atomic _Bool ab = 0;
    if (ab++ != 0 || ab != 1) ok = 0;
    if (++ab != 1 || ab != 1) ok = 0;
    ab += 2;
    if (ab != 1) ok = 0;
    ab -= 1;
    if (ab != 0) ok = 0;

    _Atomic signed char sc = 10;
    if (sc++ != 10 || sc != 11) ok = 0;
    if (++sc != 12 || sc != 12) ok = 0;
    if (sc-- != 12 || sc != 11) ok = 0;
    if (--sc != 10 || sc != 10) ok = 0;
    sc += 5;
    sc -= 3;
    sc *= 4;
    sc /= 6;
    sc %= 5;
    sc <<= 2;
    sc >>= 1;
    sc |= 0x40;
    sc &= 0x4f;
    sc ^= 0x05;
    if (sc != 0x43) ok = 0;

    _Atomic unsigned short us = 100;
    us += 50;
    us -= 20;
    us *= 3;
    us /= 10;
    us %= 25;
    us |= 0x100;
    us &= 0x10f;
    us ^= 0x05;
    us <<= 1;
    us >>= 1;
    if (us != 0x10b) ok = 0;

    _Atomic int ai = 7;
    if (ai++ != 7 || ++ai != 9 || ai-- != 9 || --ai != 7) ok = 0;
    ai *= 6;
    ai /= 3;
    ai %= 5;
    ai <<= 3;
    ai >>= 1;
    ai |= 0x100;
    ai &= 0x10f;
    ai ^= 0x0a;
    if (ai != 0x10a) ok = 0;

    _Atomic unsigned long long ull = 0x100000000ULL;
    ull += 0x55ULL;
    ull -= 0x05ULL;
    ull |= 0x0fULL;
    ull &= 0x1000000ffULL;
    ull ^= 0x0aULL;
    ull *= 2ULL;
    ull /= 2ULL;
    if (ull != 0x100000055ULL) ok = 0;

    _Atomic enum Color col = COL_A;
    col += 4;
    if (col != COL_B) ok = 0;

    // Atomic pointer arithmetic (stride = sizeof(int) = 4)
    int arr[8] = { 10, 20, 30, 40, 50, 60, 70, 80 };
    _Atomic(IntPtr) ap = &arr[1];
    int *oldp = ap++;
    if (*oldp != 20 || *ap != 30) ok = 0;
    int *newp = ++ap;
    if (*newp != 40 || *ap != 40) ok = 0;
    ap += 3;
    if (*ap != 70) ok = 0;
    ap -= 2;
    if (*ap != 50) ok = 0;
    oldp = ap--;
    if (*oldp != 50 || *ap != 40) ok = 0;
    newp = --ap;
    if (*newp != 30 || *ap != 30) ok = 0;

    // Atomic float and double (CAS loop)
    _Atomic float af = 1.5f;
    af += 2.25f;
    af -= 0.75f;
    af *= 4.0f;
    af /= 3.0f;
    float oldf = af++;
    if (oldf != 4.0f || af != 5.0f) ok = 0;
    if (++af != 6.0f || --af != 5.0f) ok = 0;

    _Atomic double ad = 10.0;
    ad += 5.5;
    ad -= 3.5;
    ad *= 2.0;
    ad /= 4.0;
    if (ad != 6.0) ok = 0;

    // Atomic 1/2/4/8-byte struct read & write
    _Atomic struct S1 as1 = { { 42 } };
    struct S1 ls1 = as1;
    if (ls1.c[0] != 42) ok = 0;
    as1 = (struct S1){ { 99 } };
    ls1 = as1;
    if (ls1.c[0] != 99) ok = 0;

    _Atomic struct Pair4 ap4 = { 11, 22 };
    struct Pair4 lp4 = ap4;
    if (lp4.a != 11 || lp4.b != 22) ok = 0;
    ap4 = (struct Pair4){ 33, 44 };
    lp4 = ap4;
    if (lp4.a != 33 || lp4.b != 44) ok = 0;

    struct Pair8 lp8 = g_pair;
    if (lp8.a != 10 || lp8.b != 20) ok = 0;
    g_pair = (struct Pair8){ 77, 88 };
    lp8 = g_pair;
    if (lp8.a != 77 || lp8.b != 88) ok = 0;

    // Atomic function param / return and compound literal
    if (ret_atomic(41) != 42) ok = 0;
    if (take_atomic(10) != 14) ok = 0;
    _Atomic int cl = (_Atomic int){ 77 };
    if (cl != 77) ok = 0;

    // Multi-threaded atomic increments: 4 threads x 100000
    pthread_t th[4];
    int ids[4] = { 0, 1, 2, 3 };
    for (int i = 0; i < 4; i++) {
        if (pthread_create(&th[i], NULL, worker, &ids[i]) != 0) ok = 0;
    }
    for (int i = 0; i < 4; i++) {
        if (pthread_join(th[i], NULL) != 0) ok = 0;
    }
    if (g_counter != 400000) ok = 0;
    if (g_sum != 1200000) ok = 0;
    if (g_bits != 0xfu) ok = 0;
    if (g_fsum != 200000.0) ok = 0;

    printf("ok=%d counter=%d sum=%lld bits=%u fsum=%.1f\n",
           ok, (int)g_counter, (long long)g_sum, (unsigned)g_bits, (double)g_fsum);
    return ok ? 0 : 1;
}
