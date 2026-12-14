/* Bit-fields wider than `int` but narrower than their declared type
   (33..63 bits): gcc gives the value an N-bit integer type -- it is not
   promoted to `int`, and arithmetic in it wraps at N bits -- while a
   64-bit standard operand wins the usual arithmetic conversions and
   computes at 64 bits. (Clang instead promotes to the declared type;
   these are the gcc semantics the harness pins.) Reads sign-/zero-extend
   the field into its declared type, stores truncate modulo 2^width. */
int printf(const char *, ...);
void *memset(void *, int, unsigned long);

enum huge { H0 = 0, H1 = 5000000000LL };

struct wide {
    unsigned long u40:40;
    long s40:40;
    unsigned long long ull37:37;
    long long ll33:33;
    unsigned long ul63:63;
    long long ll63:63;
    unsigned long ul64:64;
    long l32w:32;
};

struct arena {
    char lo;
    unsigned long mid:40;
    char hi;
    long long tail:33;
};

struct with_enum {
    enum huge h:40;
    unsigned long u:40;
};

static struct wide g = {-1, -1, -1, -1, -1, -1, -1, -1};

static struct wide ident(struct wide s) { return s; }
static unsigned long take_u40(struct wide s) { return s.u40; }

#define CK(cond, id) do { if (!(cond)) return (id); } while (0)

int main(void) {
    struct wide s = {0};

    /* reads: truncation on store, extension on read */
    s.u40 = 0x1FFFFFFFFFFUL;
    CK(s.u40 == 0xFFFFFFFFFFUL, 1);
    s.s40 = 0x1FFFFFFFFFFL;
    CK(s.s40 == -1, 2);
    s.ull37 = -1;
    CK(s.ull37 == 137438953471ULL, 3);
    s.ll33 = -1;
    CK(s.ll33 == -1, 4);
    s.ul63 = -1;
    CK(s.ul63 == 9223372036854775807UL, 5);
    s.ll63 = -1;
    CK(s.ll63 == -1, 6);
    CK(g.u40 == 0xFFFFFFFFFFUL && g.s40 == -1 && g.ll63 == -1, 7);

    /* arithmetic in the N-bit type wraps at its width */
    s.u40 = -1;
    CK(s.u40 + 1 == 0, 8);
    CK(s.u40 + 1u == 0, 9);
    s.u40 = 1;
    CK(-1 + s.u40 == 0, 10);
    s.u40 = -1;
    CK((unsigned long long)(s.u40 + 1L) == 1099511627776ULL, 11);
    CK((unsigned long long)(s.u40 + 1UL) == 1099511627776ULL, 12);
    CK((long long)(s.u40 + 1LL) == 1099511627776LL, 13);
    s.s40 = (1L << 39) - 1;
    CK(s.s40 + 0 == 549755813887L, 14);
    CK((long long)(s.s40 + 1L) == 549755813888LL, 15);
    CK((long long)(s.s40 + 0u) == 549755813887LL, 16);
    s.ull37 = -1;
    CK(s.ull37 + 1 == 0, 17);
    CK((long long)(s.ull37 + 1L) == 137438953472LL, 18);
    s.ll33 = (1LL << 32) - 1;
    CK(s.ll33 + 0 == 4294967295LL, 19);
    CK(s.ll33 + 1L == 4294967296L, 20);
    s.ul63 = -1;
    CK(s.ul63 + 1 == 0, 21);
    s.ll63 = (1LL << 62) - 1;
    CK(s.ll63 + 0 == 4611686018427387903LL, 22);

    /* unary operators wrap at the width; `!` yields int */
    s.u40 = -1;
    CK(-s.u40 == 1, 23);
    CK(~s.u40 == 0, 24);
    CK(!s.u40 == 0, 25);
    s.s40 = -1;
    CK(-s.s40 == 1 && ~s.s40 == 0, 26);

    /* shifts: result keeps the N-bit type and wraps on the left */
    s.u40 = 1UL << 39;
    CK(s.u40 << 1 == 0, 27);
    CK((unsigned long long)(s.u40 + s.u40) == 0, 28);
    s.s40 = -1;
    CK(s.s40 >> 39 == -1 && s.s40 >> 1 == -1, 29);
    s.u40 = -1;
    CK(s.u40 >> 39 == 1, 30);
    CK(1 << 2 == 4 && (s.u40 >> 1) == 549755813887UL, 31);

    /* comparisons convert the other operand to the N-bit type */
    s.u40 = -1;
    CK(s.u40 == -1, 32);
    CK(!(s.u40 < -1), 33);
    CK(s.u40 > 0, 34);
    CK(s.u40 == 0xFFFFFFFFFFUL, 35);
    CK(s.u40 / -1 == 1 && s.u40 % -1 == 0, 36);
    s.s40 = -1;
    CK(s.s40 < 0 && s.s40 + 0u < 0, 37);
    CK(s.s40 == -1, 38);

    /* narrow-vs-narrow: width is the rank, unsigned wins ties */
    s.u40 = 1UL << 39;
    s.ll33 = (1LL << 32) - 1;
    CK((unsigned long long)(s.u40 + s.ll33) == 554050781183ULL, 39);
    s.s40 = -1;
    s.u40 = 0;
    CK((long long)(s.s40 + s.u40) == 1099511627775LL, 40);
    s.ll33 = -1;
    s.ull37 = 0;
    CK((long long)(s.ll33 + s.ull37) == 137438953471LL, 41);

    /* ternary: the N-bit type propagates, a 64-bit arm wins instead */
    s.u40 = -1;
    CK((1 ? s.u40 : 1) + 1 == 0, 42);
    CK((unsigned long long)(1 ? s.u40 : 1L) == 1099511627775ULL, 43);
    CK((unsigned long long)(0 ? s.u40 : 1L) == 1ULL, 44);

    /* expression typing: _Generic sees no standard type; sizeof is the
       smallest power of two holding the width (8 here, 4 at 32 bits) */
    CK(_Generic(s.u40, unsigned long: 1, default: 0) == 0, 45);
    CK(_Generic(s.u40 + 1, unsigned long: 1, default: 0) == 0, 46);
    CK(_Generic(s.u40 + 1L, long: 1, default: 0) == 1, 47);
    CK(_Generic(s.s40, long: 1, default: 0) == 0, 48);
    CK(sizeof(s.u40 = 1) == 8 && sizeof(s.u40++) == 8, 49);
    CK(sizeof(s.u40 + 1) == 8 && sizeof(s.u40 + 1L) == 8, 50);
    CK(sizeof(s.l32w = 1) == 4, 51);
    CK(_Alignof(s.u40 + 1) == 8, 52);
    CK(sizeof((0, s.u40)) == 8, 53);
    CK(_Generic((0, s.u40), unsigned long: 1, default: 0) == 0, 54);
    CK(_Generic(s.u40 = 1, unsigned long: 1, default: 0) == 0, 55);
    CK(_Generic(s.u40 += 1, unsigned long: 1, default: 0) == 0, 56);

    /* compound assignment and ++/-- compute narrow, store truncated,
       and yield the stored (or old) N-bit value */
    s.u40 = -1;
    CK((s.u40 += 1) == 0 && s.u40 == 0, 57);
    s.u40 = -1;
    s.u40 /= -1;
    CK(s.u40 == 1, 58);
    s.s40 = (1L << 39) - 1;
    CK((s.s40 += 0) == 549755813887L, 59);
    s.u40 = -1;
    CK(s.u40++ == 0xFFFFFFFFFFUL && s.u40 == 0, 60);
    CK(++s.u40 == 1 && s.u40 == 1, 61);
    s.ll33 = -1;
    CK(--s.ll33 == -2 && s.ll33 == -2, 62);
    s.u40 = 1UL << 39;
    s.u40 <<= 1;
    CK(s.u40 == 0, 63);
    s.s40 = -1;
    s.s40 >>= 1;
    CK(s.s40 == -1, 64);

    /* switch converts labels to the N-bit discriminant type */
    s.u40 = 0;
    int r = 0;
    switch (s.u40) { case 1099511627776L: r = 1; break; default: r = 3; }
    CK(r == 1, 65);
    s.u40 = -1;
    r = 0;
    switch (s.u40) { case -1: r = 1; break; default: r = 3; }
    CK(r == 1, 66);
    s.s40 = -1;
    r = 0;
    switch (s.s40) { case 1099511627775L: r = 1; break; default: r = 3; }
    CK(r == 1, 67);

    /* neighbours are never clobbered; layout around wide fields */
    struct arena a;
    memset(&a, 0, sizeof a);
    a.lo = 'L';
    a.hi = 'H';
    a.mid = -1;
    a.tail = -1;
    CK(a.lo == 'L' && a.hi == 'H' && a.mid == 0xFFFFFFFFFFUL && a.tail == -1, 68);
    CK(sizeof(struct arena) == 16 && _Alignof(struct arena) == 8, 69);
    a.mid += 1;
    CK(a.mid == 0 && a.lo == 'L' && a.hi == 'H', 70);

    /* structs by value, initializers, compound literals */
    s.u40 = -1;
    s.s40 = -1;
    struct wide t = ident(s);
    CK(t.u40 + 1 == 0 && t.s40 == -1 && take_u40(t) == 0xFFFFFFFFFFUL, 71);
    struct wide c = (struct wide){.u40 = -1, .s40 = -5, .ll33 = 3};
    CK(c.u40 == 0xFFFFFFFFFFUL && c.s40 == -5 && c.ll33 == 3, 72);
    struct with_enum e = {H1, -1};
    CK((long long)e.h == 5000000000LL && e.u + 1 == 0, 73);

    /* casts convert the extended value as usual */
    s.u40 = -1;
    s.s40 = -1;
    CK((unsigned)s.s40 == 4294967295u, 74);
    CK((int)s.s40 == -1, 75);
    CK((double)s.u40 == 1099511627775.0, 76);

    printf("wide ok\n");
    return 0;
}
