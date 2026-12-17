/* Local objects aligned beyond a page: the prologue realigns the stack
   for them, beside ordinary locals, calls (which still see a 16-byte
   aligned stack) and recursion, each frame aligning its own copy. */
#include <stdint.h>
#include <string.h>

static int aligned_to(const void *p, uintptr_t a) { return ((uintptr_t)p & (a - 1)) == 0; }

static int leaf(int x) {
    _Alignas(8192) unsigned char page[64];
    memset(page, x, sizeof page);
    return aligned_to(page, 8192) ? page[63] : -1;
}

static int depth(int n) {
    _Alignas(16384) int big[4] = { n, n + 1, n + 2, n + 3 };
    long plain = n * 10L;
    if (!aligned_to(big, 16384)) return -1000;
    int below = n > 0 ? depth(n - 1) : 0;
    if (below < 0) return below;
    return below + big[3] + (int)(plain / 10);
}

int main(void) {
    _Alignas(65536) char huge[3] = { 1, 2, 3 };
    double d = 2.5;
    struct { _Alignas(32768) short s; } rec = { 7 };
    if (!aligned_to(huge, 65536) || !aligned_to(&rec, 32768)) return 1;
    if (leaf(9) != 9) return 2;
    if (depth(4) != (3 + 4 + 5 + 6 + 7) + (0 + 1 + 2 + 3 + 4)) return 3;
    return huge[2] + rec.s + (int)d == 12 ? 0 : 4;
}
