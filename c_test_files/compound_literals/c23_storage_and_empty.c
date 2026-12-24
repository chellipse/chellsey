// std: c23
/* C23 (N3220 6.5.2.5): a `static` storage-class specifier gives a
   compound literal static storage duration inside a function, and an
   empty initializer list zero-initializes the object. */
struct s {
    int a;
    int b;
};

int *next(void) {
    int *p = (static int[]){10, 20};
    p[0]++;
    return p;
}

struct s *next_s(void) {
    struct s *p = &(static struct s){3, 4};
    p->a++;
    return p;
}

int *next_tls(void) {
    int *p = (static thread_local int[]){10, 20};
    p[0]++;
    return p;
}

const int *get_static_ce(void) {
    return &(static constexpr int){21};
}

const int *get_ce_static(void) {
    return &(constexpr static int){22};
}

int main(void) {
    int fails = 0;

    int *a = next();
    int *b = next();
    if (a != b) fails += 1;
    if (a[0] != 12 || a[1] != 20) fails += 2;

    struct s *x = next_s();
    struct s *y = next_s();
    if (x != y || x->a != 5 || x->b != 4) fails += 4;

    struct s v = (struct s){};
    if (v.a != 0 || v.b != 0) fails += 8;
    if ((int){} != 0) fails += 16;
    int *sp = &(static int){3};
    *sp = 7;
    if (*sp != 7) fails += 32;

    int *ta = next_tls();
    int *tb = next_tls();
    if (ta != tb || ta[0] != 12 || ta[1] != 20) fails += 64;

    if (*get_static_ce() != 21 || *get_ce_static() != 22) fails += 128;
    if (get_static_ce() != get_static_ce()) fails += 256;
    if ((register int){7} != 7) fails += 512;
    if ((register constexpr int){8} != 8) fails += 1024;
    if ((constexpr register int){9} != 9) fails += 2048;

    return fails == 0 ? 0 : 1;
}
