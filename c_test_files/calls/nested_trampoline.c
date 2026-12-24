// std: gnu17
// linker: bfd
#include <stdio.h>
#include <stdlib.h>

#ifdef __SANITIZE_ADDRESS__
/* GCC's trampoline needs the real stack, even in the ASan reference run. */
const char *__asan_default_options(void) {
    return "detect_stack_use_after_return=0";
}
#endif

typedef int (*compare_fn)(const void *, const void *);

static int compare_two(compare_fn compare, int a, int b) {
    return compare(&a, &b);
}

static void sort_and_print(int direction) {
    int values[] = {4, 1, 3, 2};
    int called = 0;

    int compare(const void *lhs, const void *rhs) {
        int a = *(const int *)lhs;
        int b = *(const int *)rhs;
        called = 1;
        return direction * ((a > b) - (a < b));
    }

    compare_fn saved = &compare;
    printf("%d %d\n", saved == compare, compare_two(&compare, 1, 2));
    called = 0;
    qsort(values, sizeof values / sizeof values[0], sizeof values[0], compare);
    printf("%d %d %d %d %d\n", called, values[0], values[1], values[2], values[3]);
}

static int recurse(int depth, int (*parent)(int)) {
    int add(int value) {
        return depth + value;
    }

    if (depth == 0)
        return parent(10) + add(20);
    return recurse(depth - 1, add);
}

int main(void) {
    sort_and_print(1);
    sort_and_print(-1);
    printf("%d\n", recurse(3, NULL));
    return 0;
}
