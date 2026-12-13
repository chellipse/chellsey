/* Ternary type unification (6.5.15p4 with 6.3.1.8): the second and third
   operands undergo the usual arithmetic conversions, so the balancing can
   pick unsigned long long over long long, the arms can stay plain long over
   unsigned int, and narrow arms promote to int rather than balancing to
   their own (unsigned) types. Assigning the result to a wider type exposes
   which common type was chosen: a -1 arm that balanced to unsigned arrives
   as a large positive value, one that stayed signed arrives as -1. */
int main(void) {
    int c = 1;
    int d = 0;
    /* long long vs unsigned long -> unsigned long long: -1LL is the maximum */
    unsigned long long r1 = c ? -1LL : 1ul;
    if (r1 + 1ull != 0ull) {
        return 1;
    }
    unsigned long long r2 = d ? 1LL : -1LL;
    if (r2 + 1ull != 0ull) {
        return 2;
    }
    /* long vs unsigned int -> long (long represents every unsigned int):
       -1 stays -1, and 4294967295u stays positive */
    long r3 = d ? -1L : 1u;
    if (r3 != 1L) {
        return 3;
    }
    long r4 = c ? (long)-1 : (unsigned int)1;
    if (r4 != -1L) {
        return 4;
    }
    long r5 = c ? 4294967295u : -1;
    if (r5 != 4294967295L) {
        return 5;
    }
    /* unsigned int vs int -> unsigned int: the -1 arm wraps */
    unsigned int r6 = d ? 1u : -1;
    if (r6 != 4294967295u) {
        return 6;
    }
    /* narrow arms promote to int (6.3.1.1p2), they do not balance to the
       narrower unsigned type: (unsigned char)255 vs -1 is plain int */
    int r7 = d ? (unsigned char)255 : -1;
    if (r7 != -1) {
        return 7;
    }
    int r8 = d ? -1 : (unsigned char)255;
    if (r8 != 255) {
        return 8;
    }
    unsigned short us = 65535;
    int r9 = c ? us : -1;
    if (r9 != 65535) {
        return 9;
    }
    /* a _Bool arm promotes to int as well */
    long r10 = c ? (_Bool)256 : 2L;
    if (r10 != 1L) {
        return 10;
    }
    return 42;
}
