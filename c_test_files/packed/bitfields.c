/* Packed bit-fields straddle the units of their types, and a record may
   end inside what would be a bit-field's aligned unit: every field here is
   read back after stores, compound assignment and increments, signed ones
   sign-extending, through automatic, static and array objects, and copies.
   Sizes, alignments and offsets are as gcc lays them out. */
int printf(const char *, ...);

struct __attribute__((packed)) three {
    int x : 20;
    unsigned y : 4;
};

struct __attribute__((packed)) straddle {
    char c;
    int a : 3;
    int b : 30;
    unsigned d : 7;
};

struct __attribute__((packed)) wide {
    char c;
    long long a : 33;
    unsigned u : 31;
    long long t : 40;
};

struct __attribute__((packed)) odd {
    short s : 3;
    char c;
    int x : 17;
    unsigned long long y : 50;
};

struct mixed {
    int a : 30;
    int b : 4 __attribute__((packed));
    char c;
};

struct __attribute__((packed)) bytes {
    char a : 7;
    char b : 3;
    short s : 9;
};

union __attribute__((packed)) un {
    int a : 20;
    char c;
    long b : 40;
};

static struct straddle gs = { 'g', -3, 123456789, 100 };
static struct wide gw[2] = { { 1, -4000000000LL, 0x7fffffffu, 549755813887LL },
                             { 2, 4000000000LL, 5, -549755813888LL } };

static void show_straddle(const char *what, struct straddle v) {
    printf("%s: %d %d %d %u\n", what, v.c, v.a, v.b, v.d);
}

static void show_wide(const char *what, const struct wide *w) {
    printf("%s: %d %lld %u %lld\n", what, w->c, (long long)w->a, (unsigned)w->u,
           (long long)w->t);
}

int main(void) {
    printf("%zu %zu %zu %zu %zu %zu %zu\n", sizeof(struct three), sizeof(struct straddle),
           sizeof(struct wide), sizeof(struct odd), sizeof(struct mixed), sizeof(struct bytes),
           sizeof(union un));
    printf("%zu %zu %zu\n", _Alignof(struct mixed), _Alignof(union un),
           __builtin_offsetof(struct mixed, c));

    struct three t = { -500000, 9 };
    printf("%d %u\n", t.x, t.y);
    t.x += 1000;
    t.y++;
    printf("%d %u\n", t.x, t.y);
    t.x = 524287;
    t.y = 15;
    t.x++;
    printf("%d %u\n", t.x, t.y);

    show_straddle("static", gs);
    struct straddle s = gs;
    s.b = -s.b;
    s.a += 5;
    s.d = s.d * 2 + 1;
    show_straddle("auto", s);
    show_straddle("static again", gs);
    s.b = 536870911;
    s.b++;
    show_straddle("wrapped", s);
    gs = s;
    show_straddle("assigned", gs);

    show_wide("w0", &gw[0]);
    show_wide("w1", &gw[1]);
    for (int k = 0; k < 2; k++) {
        gw[k].a -= 3;
        gw[k].u ^= 0x55555555u;
        gw[k].t = gw[k].t / 7;
    }
    show_wide("w0'", &gw[0]);
    show_wide("w1'", &gw[1]);

    struct odd o = { -2, 'o', -65536, 0x3ffffffffffffULL };
    printf("%d %d %d %llu\n", o.s, o.c, o.x, (unsigned long long)o.y);
    o.y += 2;
    o.x -= 1;
    o.s = 3;
    printf("%d %d %d %llu\n", o.s, o.c, o.x, (unsigned long long)o.y);

    struct mixed mx = { -536870912, 7, 'x' };
    mx.b += 1;
    printf("%d %d %d\n", mx.a, mx.b, mx.c);

    struct bytes by = { -64, 3, -256 };
    by.a--;
    by.b = -4;
    by.s += 511;
    printf("%d %d %d\n", by.a, by.b, by.s);

    union un u;
    u.b = -549755813888L;
    printf("%ld %d\n", (long)u.b, u.a);
    u.a = 12345;
    printf("%d\n", u.a);
    return 0;
}
