// std: gnu17
#include <stdio.h>

static int f(int x) { return x + 1; }
typeof(f) f;
__typeof__(1L) file_object = 7;

int main(void) {
    typedef long T;
    typeof(T) x = file_object;
    __typeof(1) y = 4;
    typeof("abc") str = "gnu";
    typeof(f) *fn = f;
    const int ci = 0;
    typeof(ci) c = y;
    _Static_assert(__builtin_types_compatible_p(typeof(&c), const int *), "qualifier");
    _Static_assert(__builtin_types_compatible_p(typeof(x), long), "typedef");
    _Static_assert(sizeof(str) == 4, "array");

    int n = 2;
    typeof(n++) scalar = c;
    printf("%ld %d %s %d %d\n", x, y, str, fn(scalar), n);

    typeof(int[n++]) a, b;
    printf("%zu %zu %d\n", sizeof a, sizeof b, n);
    int three[3];
    typeof(int (*)[n++]) p = &three;
    printf("%zu %d\n", sizeof *p, n);

    int four[4], five[5];
    typeof((int (*)[n++])&four) q = &four;
    printf("%zu %d\n", sizeof *q, n);
    typeof(*(int (*)[n++])&five) v;
    printf("%zu %d\n", sizeof v, n);
    size_t size = sizeof(typeof(int[n++]));
    printf("%zu %d\n", size, n);
    size = sizeof(typeof(int (*)[n++]));
    printf("%zu %d\n", size, n);
    return 0;
}
