// std: gnu17
#include <stddef.h>

struct S { char *p; };

int main(int argc, char **argv) {
    char *p = argv[0];
    struct S s = {p};
    if (__builtin_object_size(&p[0], 0) != (size_t)-1) return 1;
    if (__builtin_object_size(&s.p[0], 2) != 0) return 2;
    if (__builtin_object_size("hello" + 2, 0) != 4) return 3;
    if (__builtin_object_size(&((char *)&s)[1], 0) != sizeof s - 1) return 4;
    return 0;
}
