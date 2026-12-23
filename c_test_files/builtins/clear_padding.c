// std: gnu17

#include <stdio.h>
#include <string.h>

#if !__has_builtin(__builtin_clear_padding)
#error missing clear_padding
#endif

struct Fields {
    unsigned first : 3;
    unsigned : 2;
    unsigned second : 4;
};

struct Nested {
    char tag;
    struct Fields fields[3];
    int tail;
} __attribute__((aligned(64)));

union Either {
    struct { char c; char d; int i; } s;
    struct { char c[3]; } t;
};

static int visits;

static struct Nested *visit(struct Nested *p) {
    ++visits;
    return p;
}

static void dump(const void *ptr, size_t size) {
    const unsigned char *bytes = ptr;
    for (size_t i = 0; i < size; ++i)
        printf("%02x", (unsigned)bytes[i]);
    putchar('\n');
}

static void arrays(int n) {
    struct Fields fields[2][n];
    memset(fields, 0xff, sizeof fields);
    __builtin_clear_padding(&fields);
    dump(fields, sizeof fields);
}

int main(void) {
    struct Nested nested;
    union Either either;
    long double extended = 1.0L;
    memset(&nested, 0xff, sizeof nested);
    memset(&either, 0xff, sizeof either);
    memset((unsigned char *)&extended + 10, 0xff, sizeof extended - 10);
    __builtin_clear_padding(visit(&nested));
    __builtin_clear_padding(&either);
    __builtin_clear_padding(&extended);
    dump(&nested, sizeof nested);
    dump(&either, sizeof either);
    dump(&extended, sizeof extended);
    arrays(3);
    int ints[2] = { 1, 2 };
    int *p = ints;
    __builtin_clear_padding(p++);
    return visits != 1 || p != ints + 1 || *p != 2;
}
