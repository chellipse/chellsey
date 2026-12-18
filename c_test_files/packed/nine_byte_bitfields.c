/* A packed 64-bit bit-field that starts mid-byte spans nine bytes: reads,
   stores, compound assignment and increments of such fields, signed and
   unsigned, full width and not, in automatic, static and array objects,
   alongside neighbours sharing their first and last bytes. */
int printf(const char *, ...);

struct __attribute__((packed)) nine {
    int a : 7;
    long b : 60;
    unsigned char c : 5;
};

struct __attribute__((packed)) full {
    unsigned char lo : 3;
    unsigned long long u : 64;
    signed char hi : 5;
};

struct __attribute__((packed)) signed_full {
    _Bool flag : 1;
    long long s : 64;
    unsigned rest : 7;
};

#pragma pack(1)
struct under_pragma {
    char tag;
    unsigned u3 : 3;
    long x : 62;
    unsigned tail : 7;
};
#pragma pack()

static struct nine gn = { -64, -576460752303423488L, 31 };
static struct full gf[2] = { { 7, 0xfedcba9876543210ULL, -16 }, { 1, 1, 15 } };

static void show_nine(const char *what, struct nine v) {
    printf("%s: %d %ld %d\n", what, v.a, (long)v.b, v.c);
}

int main(void) {
    printf("%zu %zu %zu %zu\n", sizeof(struct nine), sizeof(struct full),
           sizeof(struct signed_full), sizeof(struct under_pragma));
    show_nine("static", gn);
    struct nine n = gn;
    n.b = 576460752303423487L;
    show_nine("max", n);
    n.b++;
    show_nine("wrapped", n);
    n.b -= 12345;
    n.a = 63;
    n.c = 0;
    show_nine("updated", n);
    show_nine("static again", gn);

    for (int k = 0; k < 2; k++)
        printf("%u %llx %d\n", gf[k].lo, (unsigned long long)gf[k].u, gf[k].hi);
    gf[1].u = ~gf[0].u;
    gf[0].u += 0x10;
    gf[1].lo = 5;
    gf[0].hi = 9;
    for (int k = 0; k < 2; k++)
        printf("%u %llx %d\n", gf[k].lo, (unsigned long long)gf[k].u, gf[k].hi);

    struct signed_full s = { 1, -9223372036854775807LL - 1, 100 };
    printf("%d %lld %u\n", s.flag, (long long)s.s, s.rest);
    s.s += 1;
    s.s = -s.s;
    s.rest = 3;
    s.flag = 0;
    printf("%d %lld %u\n", s.flag, (long long)s.s, s.rest);

    struct under_pragma p = { 'p', 6, -2305843009213693952L, 127 };
    printf("%c %u %ld %u\n", p.tag, p.u3, (long)p.x, p.tail);
    p.x /= -2;
    p.u3--;
    printf("%c %u %ld %u\n", p.tag, p.u3, (long)p.x, p.tail);
    return 0;
}
