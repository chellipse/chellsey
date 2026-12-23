// std: gnu17
// `__builtin_object_size` for the cases gcc resolves statically at both
// -O0 and -O2 (whole objects, constant subobjects, string literals,
// casts, NULL). Cases gcc only resolves under optimization (a malloc'd
// pointer variable, `buf + 1` at type 1, copies through other variables)
// are covered by matching gcc at -O0 only, in the Rust unit tests.

#include <stddef.h>

struct S {
    char c;
    int a[10];
    char d[20];
};
union U {
    int i;
    char buf[8];
};

int glob[30];
static int stat1[7];

int main(int argc, char **argv) {
    (void)argc;
    int a[10];
    char buf[16];
    struct S s;
    union U u;
    int n = 0;

    n += __builtin_object_size(a, 0) == 40;
    n += __builtin_object_size(a, 1) == 40;
    n += __builtin_object_size(&a[3], 0) == 28;
    n += __builtin_object_size(&a[3], 1) == 28;
    n += __builtin_object_size(a + 3, 0) == 28;
    n += __builtin_object_size(a + 3, 2) == 28;
    n += __builtin_object_size(buf + 1, 0) == 15;
    n += __builtin_object_size(&buf[1], 1) == 15;
    n += __builtin_object_size(glob, 0) == 120;
    n += __builtin_object_size(glob + 5, 0) == 100;
    n += __builtin_object_size(stat1, 0) == 28;
    n += __builtin_object_size(&s, 1) == sizeof s;
    n += __builtin_object_size(&s.c, 1) == 1;
    n += __builtin_object_size(&s.a[2], 0) == 52;
    n += __builtin_object_size(&s.a[2], 1) == 32;
    n += __builtin_object_size(s.a, 1) == 40;
    n += __builtin_object_size(&u.buf[3], 1) == 5;
    n += __builtin_object_size("hello", 0) == 6;
    n += __builtin_object_size(&"hello"[2], 0) == 4;
    n += __builtin_object_size((char *)a, 0) == 40;
    n += __builtin_object_size((char *)&s, 0) == sizeof s;
    n += __builtin_object_size(0, 0) == (size_t)-1;
    n += __builtin_object_size(0, 1) == (size_t)-1;
    n += __builtin_object_size(0, 2) == 0;
    n += __builtin_object_size(0, 3) == 0;
    n += __builtin_object_size(&a[10], 0) == 0;
    n += __builtin_object_size(argv, 0) == (size_t)-1;
    n += __builtin_object_size(argv, 2) == 0;

    return n == 28 ? 0 : 1;
}
