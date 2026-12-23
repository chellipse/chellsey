// std: gnu17
// flags: -O2
#include <stdio.h>
#include <stdlib.h>

#define SIZES(label, p)                                                           \
    printf("%s: %zu %zu %zu %zu / %zu %zu %zu %zu\n", label,                       \
           __builtin_object_size(p, 0), __builtin_object_size(p, 1),              \
           __builtin_object_size(p, 2), __builtin_object_size(p, 3),              \
           __builtin_dynamic_object_size(p, 0), __builtin_dynamic_object_size(p, 1), \
           __builtin_dynamic_object_size(p, 2), __builtin_dynamic_object_size(p, 3))

static __attribute__((noinline))
void choose(int choice, size_t offset)
{
    struct {
        char first[9];
        char tail[5];
    } left;
    struct {
        char first[17];
        char tail[6];
    } right;
    char spare[12];

    char *p = choice ? left.first : right.first;
    SIZES("conditional", p);
    SIZES("constant offset", p + 2);
    printf("runtime offset: %zu %zu\n",
           __builtin_dynamic_object_size(p + offset, 0),
           __builtin_dynamic_object_size(p + offset, 1));

    char *q;
    switch (choice) {
    case 0:
        q = p;
        break;
    case 1:
        q = spare;
        break;
    default:
        q = right.first;
        break;
    }
    SIZES("multiple predecessors", q);
}

static __attribute__((noinline))
void heap_join(int choice, size_t n)
{
    char *left = malloc(n + 4);
    char *right = calloc(n + 6, 2);
    if (left && right) {
        char *p = choice ? left : right;
        SIZES("heap", p);
    }
    free(left);
    free(right);
}

static __attribute__((noinline))
void loop_join(unsigned bits)
{
    /* Each loop-carried pointer can become the other one on a backedge. */
    char left[6], right[19];
    char *p = left;
    char *q = right;
    for (; bits; bits >>= 1) {
        if (bits & 1) {
            char *tmp = p;
            p = q;
            q = tmp;
        }
    }
    SIZES("loop p", p);
    SIZES("loop q", q);
}

int main(int argc, char **argv)
{
    (void)argv;
    size_t offset = (unsigned)argc % 4u;
    choose(0, offset);
    choose(1, offset);
    choose(2, offset);
    heap_join(0, offset);
    heap_join(1, offset);
    loop_join((unsigned)argc);
    return 0;
}
