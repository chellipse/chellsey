/* Bit-field values (N3220 6.7.3.2p11, 6.3.1.1p2, 6.5.16): reads sign- or
   zero-extend the field and promote (every field narrower than `int`
   promotes to `int`, unsigned ones included); stores truncate modulo
   2^width (gcc's implementation-defined conversion), the expression's
   value being what the field now holds; neighbours are never clobbered. */
int printf(const char *, ...);

enum color { RED, GREEN, BLUE, WHITE };

struct bits {
    unsigned u3:3;
    int i5:5;
    signed s4:4;
    unsigned u24:24;
    char c;
    _Bool b:1;
    unsigned char uc:7;
    signed char sc:6;
    short sh:9;
    unsigned short us:16;
    enum color col:2;
    long l64:64;
    unsigned long ul32:32;
    unsigned ufull:32;
    int ifull:32;
};

static void show(const struct bits *s) {
    printf("u3=%u i5=%d s4=%d u24=%u c=%d b=%d uc=%d sc=%d sh=%d us=%d col=%d l64=%ld ul32=%lu uf=%u if=%d\n",
           s->u3, s->i5, s->s4, s->u24, s->c, s->b, s->uc, s->sc, s->sh, s->us, s->col, s->l64,
           (unsigned long)s->ul32, s->ufull, s->ifull);
}

static int sum(struct bits *p, int n) {
    int total = 0;
    for (int i = 0; i < n; i++)
        total += p[i].u3 + p[i].i5;
    return total;
}

int main(void) {
    struct bits s = {0};
    s.c = 'c';
    s.u3 = 13;              /* 13 mod 8 */
    s.i5 = 21;              /* 21 - 32 */
    s.s4 = -9;              /* -9 + 16 */
    s.u24 = 0x12345678u;
    s.b = 42;               /* a `bool` conversion, then the bit */
    s.uc = 200;
    s.sc = -33;
    s.sh = 300;
    s.us = 70000;
    s.col = BLUE;
    s.l64 = -1234567890123L;
    s.ul32 = 0x1FFFFFFFFul;
    s.ufull = 0xFFFFFFFFu;
    s.ifull = -2;
    show(&s);

    /* promotion: an unsigned field narrower than int is an int */
    printf("%d %d %d\n", s.u3 - 6 < 0, s.us - 70000 < 0, s.ufull + 1 == 0);
    printf("%d %d\n", (s.u3 = 6) - 7, (s.i5 = 17) * 2);
    printf("%d %d %d\n", s.uc << 1, -s.u3, ~s.u3);
    long wide = s.u24 * 512;  /* int arithmetic, no overflow here */
    printf("%ld\n", wide);

    /* compound assignment computes in the promoted type, then truncates */
    s.u3 = 2;
    s.u3 -= 5;
    printf("%u\n", s.u3);
    s.u3 = 7;
    s.u3 /= -1;             /* int: 7 / -1 = -7, stored as 1 */
    printf("%u\n", s.u3);
    s.u3 = 6;
    s.u3 %= -4;
    printf("%u\n", s.u3);
    s.i5 = -16;
    s.i5 >>= 2;
    printf("%d\n", s.i5);
    s.i5 = 15;
    s.i5 += 1;
    printf("%d\n", s.i5);
    s.u24 = 0xFFFFFF;
    s.u24 += 2;
    printf("%u\n", s.u24);
    s.b = 1;
    s.b += 1;               /* 2 converts to true */
    printf("%d\n", s.b);
    s.b -= 1;
    printf("%d\n", s.b);
    s.sh *= 3;
    printf("%d\n", s.sh);
    s.u3 = 1;
    s.u3 <<= 2;
    printf("%u\n", s.u3);
    s.u3 |= 3;
    s.u3 ^= 9;
    s.u3 &= 6;
    printf("%u\n", s.u3);
    s.u3 = 5;
    s.u3 *= 1.5;            /* through double: 7.5 -> 7 */
    printf("%u\n", s.u3);

    /* ++/--: wraps within the field; the value yielded is the stored one */
    s.u3 = 7;
    int post = s.u3++;
    int pre = ++s.u3;
    printf("%d %d %u\n", post, pre, s.u3);
    s.i5 = -16;
    int dec = s.i5--;
    printf("%d %d\n", dec, s.i5);
    s.i5 = 15;
    printf("%d\n", ++s.i5);
    s.b = 0;
    s.b--;
    printf("%d\n", s.b);
    s.col = WHITE;
    s.col++;
    printf("%d\n", s.col);

    /* conditions, logical operators, switch */
    s.u3 = 4;
    if (s.u3)
        printf("u3 set\n");
    s.u3 = 0;
    if (!s.u3 && s.b == 0)
        printf("u3 clear\n");
    for (s.u3 = 0; s.u3 < 5; s.u3++)
        printf("%u ", s.u3);
    printf("\n");
    s.s4 = -3;
    switch (s.s4) {
    case -3: printf("minus three\n"); break;
    default: printf("other\n");
    }
    printf("%d\n", s.s4 ? s.u24 : 0);

    /* through pointers and arrays */
    struct bits arr[3] = {0};
    for (int i = 0; i < 3; i++) {
        arr[i].u3 = i + 5;
        arr[i].i5 = -i;
        arr[i].c = 'a' + i;
    }
    struct bits *p = &arr[1];
    p->u24 = 99;
    (p + 1)->sh = -1;
    printf("%d %d %d %u %d\n", sum(arr, 3), arr[1].c, arr[2].sh, arr[1].u24, arr[0].u3);
    show(&arr[2]);

    /* assignment chains and the stored value */
    s.u3 = s.i5 = 23;       /* i5 holds -9; u3 gets -9 mod 8 */
    printf("%u %d\n", s.u3, s.i5);
    int k = (s.uc = 255) + (s.sc = 33);
    printf("%d\n", k);

    /* neighbours keep their values */
    struct { char lo; unsigned mid:4; char hi; } n = {'L', 3, 'H'};
    n.mid = 15;
    n.mid += 1;
    printf("%c %u %c\n", n.lo, n.mid, n.hi);
    volatile struct { unsigned a:3, b:3; } v = {0};
    v.a = 5;
    v.b = v.a + 1;
    printf("%u %u\n", v.a, v.b);
    return 0;
}
