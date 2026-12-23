// std: gnu17
// flags: -O2
#include <stdio.h>
#include <stdlib.h>

#define SIZES(label, p)                                                    \
    printf("%s: %zu %zu %zu %zu\n", label,                                 \
           __builtin_object_size(p, 0), __builtin_object_size(p, 2),       \
           __builtin_dynamic_object_size(p, 1),                            \
           __builtin_dynamic_object_size(p, 3))

static __attribute__((noinline))
void *raw(size_t bytes)
{
    return malloc(bytes);
}

static void *matrix(size_t ignored, size_t rows, size_t cols)
    __attribute__((alloc_size(2, 3), noinline));

static void *matrix(size_t ignored, size_t rows, size_t cols)
{
    (void)ignored;
    return raw(rows * cols);
}

static __attribute__((noinline, alloc_size(1)))
void *allocate(size_t bytes)
{
    return raw(bytes);
}

int main(int argc, char **argv)
{
    (void)argv;
    size_t count = 2u + (unsigned)argc % 8u;
    char *p = malloc(17);
    char *q = calloc(count, 6);
    char *m = matrix(100, 3, 7);
    char *w = allocate(count++);
    if (!p || !q || !m || !w) {
        free(p);
        free(q);
        free(m);
        free(w);
        return 1;
    }
    SIZES("malloc", p);
    SIZES("calloc", q);
    SIZES("alloc_size product", m);
    SIZES("alloc_size runtime", w);
    SIZES("malloc interior", p + 2);
    char *r = realloc(p, count + 23);
    if (r) {
        SIZES("realloc", r);
        free(r);
    } else {
        free(p);
    }
    free(q);
    free(m);
    free(w);
    return 0;
}
