#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

#define CHECK(cond) do { if (!(cond)) { \
    fprintf(stderr, "line %d: %s\n", __LINE__, #cond); return 1; \
} } while (0)

// Reads end exactly at a protected page; an oversized read faults even when
// its unwanted high bytes would otherwise be masked by a later conversion.
#define MEMORY_CASE(name, T, R, old_value, new_value) \
    R load_##name(T *); \
    R store_##name(T *, R); \
    static int stores_##name(void) { \
        T buf[16]; \
        for (int i = 0; i < 16; ++i) buf[i] = (T)1; \
        buf[2] = (T)(old_value); \
        CHECK(store_##name(&buf[2], (R)(new_value)) == (R)(T)(new_value)); \
        for (int i = 0; i < 16; ++i) \
            CHECK(buf[i] == (i == 2 ? (T)(new_value) : (T)1)); \
        return 0; \
    } \
    static int loads_##name(char *end) { \
        T *p = (T *)(end - sizeof(T)); \
        *p = (T)(old_value); \
        CHECK(load_##name(p) == (R)(T)(old_value)); \
        CHECK(store_##name(p, (R)(new_value)) == (R)(T)(new_value)); \
        CHECK(*p == (T)(new_value)); \
        return 0; \
    }

MEMORY_CASE(sc, signed char, long, -101, -37)
MEMORY_CASE(uc, unsigned char, unsigned long, 233, 247)
MEMORY_CASE(ss, short, long, -30001, -23456)
MEMORY_CASE(us, unsigned short, unsigned long, 60001, 54321)
MEMORY_CASE(si, int, long, -123456789, -987654321)
MEMORY_CASE(ui, unsigned int, unsigned long, 3000000000u, 4000000000u)
MEMORY_CASE(sl, long, long, -1234567890123l, -9876543210123l)
MEMORY_CASE(ul, unsigned long, unsigned long, 0x8000000000000000ul, 0xfffffffffffffffful)
MEMORY_CASE(bool, _Bool, long, 1, 256)

// All six integer argument registers, including the byte REX names sil/dil
// and extended r8/r9 registers. GCC observes and changes the parameter objects.
#define PARAM_CASE(name, S, U, b0, d0, f0, b1, d1, f1) \
    int params_##name(S, U, S, U, S, U); \
    int touch_##name(S *a, U *b, S *c, U *d, S *e, U *f) { \
        CHECK((uintptr_t)a % _Alignof(S) == 0 && (uintptr_t)b % _Alignof(U) == 0); \
        CHECK((uintptr_t)c % _Alignof(S) == 0 && (uintptr_t)d % _Alignof(U) == 0); \
        CHECK((uintptr_t)e % _Alignof(S) == 0 && (uintptr_t)f % _Alignof(U) == 0); \
        CHECK(*a == -1 && *b == (U)(b0) && *c == -3 && *d == (U)(d0) && *e == -5 && *f == (U)(f0)); \
        *a = 11; *b = (U)(b1); *c = -12; *d = (U)(d1); *e = 13; *f = (U)(f1); \
        return 0; \
    }

PARAM_CASE(char, signed char, unsigned char, 200, 201, 202, 240, 241, 242)
PARAM_CASE(short, short, unsigned short, 50000, 50001, 50002, 60000, 60001, 60002)
PARAM_CASE(int, int, unsigned int, 3000000000u, 3000000001u, 3000000002u, 4000000000u, 4000000001u, 4000000002u)
PARAM_CASE(long, long, unsigned long, 0x8000000000000000ul, 7, 9, 0xfffffffffffffffful, 17, 19)

int mixed_locals(void);
int touch_mixed(char *a, short *b, int *c, long *d, _Bool *e, long **f) {
    CHECK((uintptr_t)b % _Alignof(short) == 0 && (uintptr_t)c % _Alignof(int) == 0);
    CHECK((uintptr_t)d % _Alignof(long) == 0 && (uintptr_t)f % _Alignof(long *) == 0);
    CHECK(*a == -1 && *b == -2 && *c == -3 && *d == -4 && *e == 1 && *f == d);
    *a = 31; *b = 32000; *c = 1234567; *d = -9876543210l; *e = 0; *f = d;
    return 0;
}

long update_int(int *);

int main(int argc, char **argv) {
    CHECK(argc == 2);
    if (strcmp(argv[1], "stores") == 0) {
        CHECK(stores_sc() == 0); CHECK(stores_uc() == 0);
        CHECK(stores_ss() == 0); CHECK(stores_us() == 0);
        CHECK(stores_si() == 0); CHECK(stores_ui() == 0);
        CHECK(stores_sl() == 0); CHECK(stores_ul() == 0);
        CHECK(stores_bool() == 0);
        int buf[4] = { -20, -30, 101, 102 };
        CHECK(update_int(buf) == -30);
        CHECK(buf[0] == -13 && buf[1] == -29 && buf[2] == 101 && buf[3] == 102);
    } else if (strcmp(argv[1], "loads") == 0) {
        long page = sysconf(_SC_PAGESIZE);
        CHECK(page > 0);
        char *mem = mmap(NULL, (size_t)page * 2, PROT_READ | PROT_WRITE,
                         MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        CHECK(mem != MAP_FAILED);
        CHECK(mprotect(mem + page, (size_t)page, PROT_NONE) == 0);
        char *end = mem + page;
        CHECK(loads_sc(end) == 0); CHECK(loads_uc(end) == 0);
        CHECK(loads_ss(end) == 0); CHECK(loads_us(end) == 0);
        CHECK(loads_si(end) == 0); CHECK(loads_ui(end) == 0);
        CHECK(loads_sl(end) == 0); CHECK(loads_ul(end) == 0);
        CHECK(loads_bool(end) == 0);
        CHECK(munmap(mem, (size_t)page * 2) == 0);
    } else if (strcmp(argv[1], "params") == 0) {
        CHECK(params_char(-1, 200, -3, 201, -5, 202) == 0);
        CHECK(params_short(-1, 50000, -3, 50001, -5, 50002) == 0);
        CHECK(params_int(-1, 3000000000u, -3, 3000000001u, -5, 3000000002u) == 0);
        CHECK(params_long(-1, 0x8000000000000000ul, -3, 7, -5, 9) == 0);
        CHECK(mixed_locals() == 0);
    } else {
        CHECK(!"unknown scenario");
    }
    puts("sized memory OK");
    return 0;
}
