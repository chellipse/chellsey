int printf(const char *, ...);

static inline __attribute__((always_inline)) unsigned mix(unsigned x) {
    x ^= x << 7;
    x ^= x >> 9;
    return x * 3 + 1;
}

static __attribute__((noipa)) unsigned opaque(unsigned x) {
    return x + 1;
}

static __attribute__((noinline)) unsigned stay(unsigned x) {
    return x + 2;
}

static unsigned chunky(unsigned x) {
#define STEP x = mix(x)
#define FOUR STEP; STEP; STEP; STEP
    FOUR; FOUR; FOUR; FOUR;
#undef FOUR
#undef STEP
    return opaque(x) + stay(x);
}

unsigned ordinary(unsigned x) {
    return chunky(x);
}

__attribute__((flatten)) unsigned flattened(unsigned x) {
    return chunky(x);
}

int main(void) {
    printf("%u %u\n", ordinary(13), flattened(13));
    return 0;
}
