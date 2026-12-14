/* `static` functions have internal linkage (N3220 6.2.2p3); a later
   declaration without a storage class, or with `extern`, keeps it (p4–p5),
   and a block-scope declaration names the same function. */
static int twice(int x);

static int twice(int x) { return 2 * x; }

int twice(int x);
extern int twice(int x);

static int helper(void) { return 5; }

static void touch(int *p) { *p += 1; }

int main(void) {
    extern int helper(void);
    int v = 0;
    touch(&v);
    return twice(20) + helper() + v; /* 40 + 5 + 1 = 46 */
}
