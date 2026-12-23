// std: gnu17
#include <stdio.h>

int x = 7;
static __auto_type file = 9L;
static __auto_type file_address = &x;
typedef unsigned short T;

static int add(int n) { return n + 1; }

int main(void) {
    __auto_type x = x;
    __auto_type T = (T)4;
    static __auto_type stored = &file;
    const volatile int cv = 2;
    const int array[] = {3, 5};
    _Atomic int source = 6;
    __auto_type value = cv;
    __auto_type elem = array;
    __auto_type fn = add;
    __auto_type copy = source;
    _Atomic __auto_type atomic = 8;
    struct S { int n; } s = {11};
    __auto_type record = s;
    _Static_assert(__builtin_types_compatible_p(typeof(&value), int *), "qualifiers");
    _Static_assert(__builtin_types_compatible_p(typeof(elem), const int *), "array");
    _Static_assert(__builtin_types_compatible_p(typeof(fn), int (*)(int)), "function");
    _Static_assert(__builtin_types_compatible_p(typeof(T), unsigned short), "typedef shadow");
    _Static_assert(__builtin_types_compatible_p(typeof(&copy), int *), "atomic conversion");
    _Static_assert(__builtin_types_compatible_p(typeof(&atomic), _Atomic int *), "atomic specifier");
    for (__auto_type i = 0; i < 2; ++i)
        value += fn(elem[i]);
    int n = 2;
    int vla[n];
    __auto_type p = &vla;
    printf("%d %d %ld %d %d %d %d %d %zu\n",
           x, T, *stored, *file_address, value, copy, atomic, record.n, sizeof *p);
    return 0;
}
