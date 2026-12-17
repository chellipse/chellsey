/* `__builtin_alloca` and <alloca.h>'s `alloca`: blocks that live until the
   function returns, one per loop iteration, sized at run time; recursion
   with a live block in every frame; calls with stack arguments while blocks
   are live; 16-byte alignment; a block as large as a few hundred KiB. */
#include <alloca.h>
int printf(const char *, ...);

static long wide(long a, long b, long c, long d, long e, long f, long g, long h, long i) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i;
}

static long many_blocks(int n) {
    long *blocks[8];
    for (int i = 0; i < 8; i++) {
        blocks[i] = __builtin_alloca((unsigned long)(n + i) * sizeof(long));
        for (int j = 0; j < n + i; j++)
            blocks[i][j] = i * 100 + j;
    }
    long sum = 0;
    for (int i = 0; i < 8; i++)
        for (int j = 0; j < n + i; j++)
            sum += blocks[i][j] + wide(i, j, 1, 2, 3, 4, 5, 6, 7);
    return sum;
}

static long recurse(int depth) {
    unsigned char *buf = alloca(32 + depth);
    for (int i = 0; i < 32 + depth; i++)
        buf[i] = (unsigned char)(i * 7 + depth);
    long below = depth > 0 ? recurse(depth - 1) : 0;
    long sum = 0;
    for (int i = 0; i < 32 + depth; i++)
        sum += buf[i];
    return below + sum;
}

static int aligned(int n) {
    int ok = 1;
    for (int i = 1; i <= n; i++) {
        char *p = __builtin_alloca(i);
        p[0] = 1;
        ok &= ((unsigned long)p % 16) == 0;
    }
    return ok;
}

static long large(void) {
    unsigned long n = 300 * 1024;
    unsigned char *big = alloca(n);
    for (unsigned long i = 0; i < n; i++)
        big[i] = (unsigned char)(i ^ (i >> 8));
    long sum = 0;
    for (unsigned long i = 0; i < n; i += 97)
        sum += big[i];
    return sum + wide(1, 2, 3, 4, 5, 6, 7, 8, big[n - 1]);
}

/* a small static helper, called in a loop: each call's block goes at its
   return, so 200000 calls of 1 KiB never need more than one */
static int scratch(int seed) {
    unsigned char *tmp = __builtin_alloca(1024);
    for (int i = 0; i < 1024; i += 64)
        tmp[i] = (unsigned char)(seed + i);
    return tmp[seed % 16 * 64];
}

static long helper_loop(void) {
    long s = 0;
    for (int i = 0; i < 200000; i++)
        s += scratch(i);
    return s;
}

int main(void) {
    printf("blocks %ld\n", many_blocks(5));
    printf("helper_loop %ld\n", helper_loop());
    printf("recurse %ld\n", recurse(40));
    printf("aligned %d\n", aligned(40));
    printf("large %ld\n", large());
    return 0;
}
