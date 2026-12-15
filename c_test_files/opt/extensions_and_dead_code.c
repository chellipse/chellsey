/* Extensions a simplifier may and may not drop, and dead code beside live
   effects. A sign-extended byte converted to unsigned int is not already
   zero-extended (-1 becomes 4294967295, not 2^64-1); a masked value is
   already an unsigned char; narrow values carried around loops keep their
   type's range; unused computations next to calls, stores and volatile
   reads must not take those with them. */
int printf(const char *, ...);

static unsigned long widen(signed char sc) {
    unsigned int u = (unsigned int)sc;
    return (unsigned long)u;
}

static unsigned char low_byte(unsigned long x) {
    unsigned long m = x & 255UL;
    return (unsigned char)m;
}

static int take_char(signed char c) { return c * 3; }

static int carried(int n) {
    unsigned char uc = 0;
    signed char sc = 0;
    unsigned short us = 65000;
    int sum = 0;
    for (int i = 0; i < n; i++) {
        uc = uc + 97;
        sc = (signed char)(sc + 101);
        us = (unsigned short)(us + 1000);
        sum += uc + sc + (us >> 3) + (int)(signed char)uc;
    }
    return sum;
}

static int counter;

static int bump(void) { return ++counter; }

static int effects(int n) {
    volatile int seen = 0;
    int unused = 0;
    for (int i = 0; i < n; i++) {
        int waste = i * 7 + 3;
        unused += waste / 3;
        if (bump() & 1)
            seen = seen + 1;
    }
    (void)seen;
    return counter * 10 + seen;
}

int main(void) {
    printf("%lu %lu %lu\n", widen(-1), widen(5), widen(-128));
    printf("%u %u %d\n", low_byte(0x1234), low_byte(255), take_char((signed char)low_byte(0x80)));
    printf("%d %d\n", carried(3), carried(50));
    int first = effects(5); /* sequenced: both calls share `counter` */
    printf("%d %d\n", first, effects(4));
    return 0;
}
