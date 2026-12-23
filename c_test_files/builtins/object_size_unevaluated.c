// std: gnu17
#include <stddef.h>

int bad(void) __attribute__((error("unevaluated index")));

int main(void) {
    char a[4], *p = a;
    int i = 0;
    if (__builtin_object_size(p++, 0) != (size_t)-1) return 1;
    if (__builtin_dynamic_object_size(&a[i++], 2) != 0) return 2;
    if (__builtin_object_size(&a[bad()], 0) != (size_t)-1) return 3;
    return p != a || i != 0;
}
