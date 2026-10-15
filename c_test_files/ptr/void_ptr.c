// ME-8 batch 4: `void *`, the generic object pointer. Any object pointer
// converts to and from it implicitly (6.3.2.3p1) — through assignment,
// initialization, arguments, and returns — and it compares against any
// object pointer (6.5.9p5). `(void *)0` is a null pointer constant
// (6.3.2.3p3), and a `?:` with a `void *` arm yields `void *` (6.5.15p6).
// libc's allocator hands out `void *` (no `free` yet: `void` functions are
// still TBD). Returns 0.

void *malloc(unsigned long size);
void *memset(void *s, int c, unsigned long n);

void *identity(void *p) {
    return p;
}

int *as_int(void *p) {
    return p;
}

int read_via(void *p) {
    int *q = p;
    return *q;
}

int main(void) {
    int x = 5;
    void *v = &x;
    int *p = v;
    *p += 1;
    if (x != 6) return 1;
    if (read_via(&x) != 6) return 2;
    if (*as_int(identity(&x)) != 6) return 3;
    p = identity(p);
    if (*p != 6) return 4;

    // equality: either side `void *`, the other converting to it
    if (v != p) return 5;
    if (!(p == v)) return 6;
    if (v == 0) return 7;
    if (v == (void *)0) return 8;
    if ((void *)0 == p) return 9;
    if (!(v <= v)) return 10;

    // `(void *)0` initializes, assigns, and tests as a null pointer
    int *n = (void *)0;
    if (n) return 11;
    n = (void *)(1 - 1);
    if (n != 0) return 12;
    long *ln = (void *)0;
    if (ln != (void *)0) return 13;

    // `?:`: a null pointer constant arm takes the other arm's type; a
    // `void *` arm makes the result `void *`
    int c = 1;
    if (*(c ? p : (void *)0) != 6) return 14;
    void *w = c ? p : v;
    if (w != &x) return 15;
    w = c ? (void *)0 : p;
    if (w) return 16;
    if (!(c ? v : p)) return 17;

    // truth tests and `bool` conversion
    bool b = v;
    if (!b) return 18;
    if (!v || !(v && p)) return 19;

    // pointers to `void *`, and arrays of them
    void *vs[2];
    vs[0] = &x;
    vs[1] = (void *)0;
    void **pp = vs;
    if (*pp != &x) return 20;
    if (pp[1]) return 21;
    int *back = pp[0];
    if (*back != 6) return 22;

    // the allocator: fill, clear, sum
    int *buf = malloc(8 * 4);
    if (!buf) return 23;
    for (int i = 0; i < 8; i++)
        buf[i] = i * i;
    if (buf[7] != 49) return 24;
    void *r = memset(buf + 4, 0, 4 * 4);
    if (r != buf + 4) return 25;
    int sum = 0;
    for (int i = 0; i < 8; i++)
        sum += buf[i];
    if (sum != 14) return 26;

    return 0;
}
