// std: c23
#include <stdio.h>

int main(void) {
    const int ci = 3;
    typeof(ci) c = ci;
    typeof_unqual(ci) i = c;
    typeof_unqual(_Atomic(int)) plain = 4;
    typeof_unqual(const int *const) p = &ci;
    typeof_unqual(const int[2][3]) data = {{0}};
    _Static_assert(__builtin_types_compatible_p(typeof(&plain), int *));
    _Static_assert(__builtin_types_compatible_p(typeof(&p), const int **));
    p = &c;
    data[1][2] = plain;
    int n = 2;
    typeof_unqual(const int[n++]) a;
    a[0] = i;
    printf("%d %d %zu %d %d\n", *p, data[1][2], sizeof a, a[0], n);
    return 0;
}
