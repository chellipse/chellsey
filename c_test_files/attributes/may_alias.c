// std: gnu17
#include <stdio.h>
#include <stdint.h>
#include <string.h>

// Accesses through a may_alias type may alias accesses through any
// other type (gcc: the type's accesses are treated like char accesses
// for strict-aliasing purposes). chellsey's alias analysis is
// type-blind, so these already work; the point of the test is pinning
// that behaviour at -O2 against gcc.
typedef uint32_t u32_may_alias __attribute__((may_alias));

struct __attribute__((may_alias)) pun_t {
    uint32_t x;
};

__attribute__((noinline)) uint32_t via_alias(u32_may_alias *p, uint32_t *q) {
    *p = 0x11223344u;
    return *q;
}

__attribute__((noinline)) uint32_t via_plain(uint32_t *q, u32_may_alias *p) {
    *q = 7u;
    return *p;
}

__attribute__((noinline)) uint32_t via_struct(struct pun_t *s, uint32_t *q) {
    s->x = 9u;
    return *q;
}

__attribute__((noinline)) uint32_t loop_pun(u32_may_alias *p, uint32_t *q) {
    uint32_t sum = 0;
    for (uint32_t i = 1; i <= 4; i++) {
        *p = i;
        sum += *q;
    }
    return sum;
}

int main(void) {
    uint32_t v = 0;
    printf("%08x %u %u %u\n", via_alias((u32_may_alias *)&v, &v), via_plain(&v, (u32_may_alias *)&v),
           via_struct((struct pun_t *)&v, &v), loop_pun((u32_may_alias *)&v, &v));

    // Byte-wise punning through a may_alias record.
    struct pun_t s;
    memset(&s, 0, sizeof s);
    unsigned char *bytes = (unsigned char *)&s;
    bytes[0] = 0x2a;
    printf("%u\n", s.x); // little-endian target: 42
    return 0;
}
