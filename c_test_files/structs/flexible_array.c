/* A flexible array member (N3220 6.7.3.2p20): it adds no size beyond
   alignment padding and indexes into storage allocated past the struct. */
void *malloc(unsigned long);
void free(void *);

struct buf {
    long len;
    int data[];
};

struct chars {
    int n;
    char c[];
};

static_assert(sizeof(struct buf) == 8);
static_assert(sizeof(struct chars) == 4);
static_assert(__builtin_offsetof(struct chars, c) == 4);

int main(void) {
    struct buf *b = malloc(sizeof(struct buf) + 5 * sizeof(int));
    b->len = 5;
    for (int i = 0; i < b->len; i++)
        b->data[i] = i * i;
    int total = 0;
    int *p = b->data;
    for (int i = 0; i < 5; i++)
        total += p[i];
    free(b);
    return total;
}
