// std: gnu17
// `__builtin_dynamic_object_size`: the statically known answers match
// `__builtin_object_size` at both -O0 and -O2; for a VLA it computes
// the runtime size (gcc gives that under optimization and -1 at -O0,
// so only level-invariant facts are asserted here).

#include <stddef.h>

int glob[30];

int main(int argc, char **argv) {
    int a[10];
    int n = argc + 4;
    int vla[n];

    if (__builtin_dynamic_object_size(a, 0) != 40) return 1;
    if (__builtin_dynamic_object_size(a, 1) != 40) return 2;
    if (__builtin_dynamic_object_size(glob, 0) != 120) return 3;
    if (__builtin_dynamic_object_size(0, 0) != (size_t)-1) return 4;
    if (__builtin_dynamic_object_size(0, 2) != 0) return 5;
    if (__builtin_dynamic_object_size(argv, 0) != (size_t)-1) return 6;

    /* Runtime VLA size: agrees across types at every level. */
    if (__builtin_dynamic_object_size(vla, 0)
        != __builtin_dynamic_object_size(vla, 1)) return 7;
    if (__builtin_dynamic_object_size(vla, 0) == 0) return 8;
    return 0;
}
