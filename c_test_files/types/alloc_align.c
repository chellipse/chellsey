// std: gnu17
#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>

// alloc_align(pos[, scale]): the returned pointer is aligned to the
// value of parameter pos (times scale). assume_aligned(n) on a
// function promises the return value's alignment;
// __builtin_assume_aligned(ptr, n) is an identity gcc uses to feed
// alignment facts to codegen. chellsey records/validates all three
// but emits no alignment-assuming accesses, so results match gcc's
// without the optimization.
__attribute__((assume_aligned(32))) void *myalloc(unsigned long n) {
    return aligned_alloc(32, (n + 31) & ~31ul);
}

__attribute__((alloc_align(1))) void *myalloc2_rows(unsigned long align, unsigned long n) {
    return aligned_alloc((unsigned)align, (n + align - 1) & ~(align - 1));
}

__attribute__((alloc_align(2))) void *myalloc3(unsigned long n, unsigned long rows) {
    return aligned_alloc((unsigned)rows, (n + 63) & ~63ul);
}

int main(void) {
    void *p = aligned_alloc(64, 128);
    printf("mod64=%d\n", (int)((uintptr_t)p % 64 == 0));

    void *q = __builtin_assume_aligned(p, 32);
    char buf[64];
    memset(buf, 'A', sizeof buf);
    memcpy(q, buf, 64);

    void *r = myalloc(64);
    void *s = myalloc2_rows(32, 64);
    void *t = myalloc3(64, 16);
    printf("my32=%d my2=%d my3=%d %c%c\n", (int)((uintptr_t)r % 32 == 0),
           (int)((uintptr_t)s % 32 == 0), (int)((uintptr_t)t % 64 == 0), *(char *)q,
           *(char *)p);
    free(p);
    free(r);
    free(s);
    free(t);
    return 0;
}
