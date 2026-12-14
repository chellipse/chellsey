/* Initializing bit-fields (N3220 6.7.10): positional initializers skip
   unnamed bit-fields (p9), designators name fields, values convert as by
   assignment and truncate, and static objects get the fields bit-packed
   into their data image (constant expressions only, p4). */
int printf(const char *, ...);

struct flags {
    unsigned a:3;
    int :5;
    int b:4;
    unsigned :0;
    unsigned c:20;
    _Bool d:1;
    char e;
};

struct outer {
    struct flags f;
    int tail:7;
    struct { short x:5, y:5; } pt[2];
};

union variant {
    int :8;
    unsigned small:4;
    unsigned big;
};

struct mixed { void *p; unsigned n:9; double d; signed char t:3; };

static int counter;
static int next(void) { return ++counter; }

/* static storage: every field folded into the image */
struct flags g1 = {5, -3, 0xABCDE, 1, 'g'};
struct flags g2 = {.c = 1048575, .a = 9, .e = 'h'};
static struct outer g3 = {{1, 2, 3, 0, 'o'}, -1, {{1, -1}, {.y = 15, .x = -16}}};
union variant g4 = {13};
union variant g5 = {.big = 0xDEADBEEF};
struct mixed g6 = {&counter, 511, 2.5, -4};
struct flags garr[] = {[2] = {.b = 7}, {1, 1, 1, 1, 1}, [0].c = 77};
const struct { unsigned lo:4, hi:4; } gconst = {0x1F, 0x2E};   /* truncated */
struct flags gzero;
struct flags gover = {.a = 1, .a = 6, .b = 2};

static void show(const char *name, const struct flags *f) {
    printf("%s: a=%u b=%d c=%u d=%d e=%c\n", name, f->a, f->b, f->c, f->d, f->e ? f->e : '-');
}

static void bytes(const void *p, unsigned long n) {
    const unsigned char *b = p;
    for (unsigned long i = 0; i < n; i++)
        printf("%02x", b[i]);
    printf("\n");
}

int main(void) {
    show("g1", &g1);
    show("g2", &g2);
    show("g3.f", &g3.f);
    printf("g3: %d %d %d %d %d\n", g3.tail, g3.pt[0].x, g3.pt[0].y, g3.pt[1].x, g3.pt[1].y);
    printf("g4: %u %08x g5: %u %08x\n", g4.small, g4.big, g5.small, g5.big);
    printf("g6: %d %u %.1f %d\n", g6.p == &counter, g6.n, g6.d, g6.t);
    for (int i = 0; i < 4; i++)
        show("garr", &garr[i]);
    printf("gconst: %u %u\n", gconst.lo, gconst.hi);
    show("gzero", &gzero);
    show("gover", &gover);
    bytes(&g1, sizeof g1);
    bytes(&g2, sizeof g2);

    /* automatic storage */
    struct flags l1 = {5, -3, 0xABCDE, 1, 'l'};
    struct flags l2 = {.d = 1, .b = -8};
    struct flags l3 = {next(), 2, 3};
    struct outer l4 = {.f.b = 3, .pt[1].y = -2, .f = {.a = 2}, 64};
    struct outer l5 = {1, 2, 3, 4, 'x', 5, 6, 7, 8, 9};   /* brace elision */
    struct flags l6 = l1;
    struct flags l7 = {{4}, {-1}};
    union variant l8 = {.small = 31};
    struct mixed l9 = {0, 1000, -1.0, 3};
    struct flags larr[3] = {[1].a = 3, [1].c = 5, [2] = {.e = 'z'}};
    show("l1", &l1);
    show("l2", &l2);
    show("l3", &l3);
    show("l4.f", &l4.f);
    printf("l4: %d %d %d %d %d\n", l4.tail, l4.pt[0].x, l4.pt[0].y, l4.pt[1].x, l4.pt[1].y);
    show("l5.f", &l5.f);
    printf("l5: %d %d %d %d %d\n", l5.tail, l5.pt[0].x, l5.pt[0].y, l5.pt[1].x, l5.pt[1].y);
    show("l6", &l6);
    show("l7", &l7);
    printf("l8: %u\n", l8.small);
    printf("l9: %d %u %.1f %d\n", l9.p == 0, l9.n, l9.d, l9.t);
    for (int i = 0; i < 3; i++)
        show("larr", &larr[i]);
    return 0;
}
