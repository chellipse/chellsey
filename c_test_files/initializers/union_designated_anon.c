// std: c17
#include <stdio.h>

struct AnonPair {
    int tag;
    union {
        struct {
            int x, y;
        };
        long z;
    };
};

struct AnonTriple {
    union {
        struct {
            int a, b, c;
        };
        long w;
    };
    int tail;
};

union NamedSub {
    struct {
        int x, y;
    } s;
    long z;
};

struct WrapUnion {
    union NamedSub u;
};

struct Deep {
    union {
        struct {
            int a;
            union {
                struct {
                    int b, c;
                };
                long d;
            };
            int e;
        };
        long big[4];
    };
};

union UnionInUnion {
    union {
        struct {
            int p, q;
        };
        long r;
    };
    double d;
};

static struct AnonPair gs1 = { .tag = 1, .x = 10, .y = 20 };
static struct AnonPair gs2 = { .tag = 2, .z = 0x1122334455667788LL, .x = 30 };
static struct AnonPair gs3 = { .tag = 3, .x = 10, .z = 0x1122334455667788LL, .y = 40 };
static struct AnonTriple gs_pos = { .a = 7, 8, 9, 10 };
static union NamedSub gu1 = { .s.x = 11, .s.y = 22 };
static union NamedSub gu2 = { .s = { 1, 2 }, .s.y = 3 };
static union NamedSub gu3 = { .s.x = 1, .s.y = 2, .s = { .y = 4 } };
static struct Deep gd1 = { .a = 1, .b = 2, .c = 3, .e = 4 };
static struct Deep gd2 = { .a = 1, .b = 2, .c = 3, .e = 4, .d = 99 };
static struct Deep gd3 = { .a = 1, .b = 2, .c = 3, .e = 4, .big[0] = 777 };
static union UnionInUnion guiu1 = { .p = 5, .q = 6 };
static union UnionInUnion guiu2 = { .p = 5, .q = 6, .r = 88 };
static union UnionInUnion guiu3 = { .p = 5, .r = 88, .q = 9 };
static struct AnonPair garr[2] = {
    [0].tag = 1, [1].tag = 2, [0].x = 10, [1].x = 20, [0].y = 11, [1].y = 21,
};
static struct AnonPair *gcl = &(struct AnonPair){ .tag = 9, .x = 41, .y = 42 };

int main(void) {
    struct AnonPair s1 = { .tag = 1, .x = 10, .y = 20 };
    struct AnonPair s2 = { .tag = 2, .z = 0x1122334455667788LL, .x = 30 };
    struct AnonPair s3 = { .tag = 3, .x = 10, .z = 0x1122334455667788LL, .y = 40 };
    struct AnonTriple s_pos = { .a = 7, 8, 9, 10 };
    union NamedSub u1 = { .s.x = 11, .s.y = 22 };
    union NamedSub u2 = { .s = { 1, 2 }, .s.y = 3 };
    union NamedSub u3 = { .s.x = 1, .s.y = 2, .s = { .y = 4 } };
    union NamedSub src = { .s = { 50, 60 } };
    struct WrapUnion wu = { .u = src, .u.s.x = 70 };
    struct Deep d1 = { .a = 1, .b = 2, .c = 3, .e = 4 };
    struct Deep d2 = { .a = 1, .b = 2, .c = 3, .e = 4, .d = 99 };
    struct Deep d3 = { .a = 1, .b = 2, .c = 3, .e = 4, .big[0] = 777 };
    union UnionInUnion uiu1 = { .p = 5, .q = 6 };
    union UnionInUnion uiu2 = { .p = 5, .q = 6, .r = 88 };
    union UnionInUnion uiu3 = { .p = 5, .r = 88, .q = 9 };
    struct AnonPair arr[2] = {
        [0].tag = 1, [1].tag = 2, [0].x = 10, [1].x = 20, [0].y = 11, [1].y = 21,
    };
    struct AnonPair cl = (struct AnonPair){ .tag = 8, .x = 31, .y = 32 };
    static struct AnonPair ls = { .tag = 5, .x = 15, .y = 25 };

    printf("g:%d,%d,%d|%d,%d,%d|%d,%d,%d|%d,%d,%d,%d\n",
           gs1.tag, gs1.x, gs1.y, gs2.tag, gs2.x, gs2.y, gs3.tag, gs3.x, gs3.y,
           gs_pos.a, gs_pos.b, gs_pos.c, gs_pos.tail);
    printf("gu:%d,%d|%d,%d|%d,%d|gd:%d,%d,%d,%d|%d,%ld,%d|%ld,%ld\n",
           gu1.s.x, gu1.s.y, gu2.s.x, gu2.s.y, gu3.s.x, gu3.s.y,
           gd1.a, gd1.b, gd1.c, gd1.e, gd2.a, gd2.d, gd2.e, gd3.big[0], gd3.big[1]);
    printf("guiu:%d,%d|%ld|%d,%d|garr:%d,%d,%d,%d,%d,%d|gcl:%d,%d,%d\n",
           guiu1.p, guiu1.q, guiu2.r, guiu3.p, guiu3.q,
           garr[0].tag, garr[0].x, garr[0].y, garr[1].tag, garr[1].x, garr[1].y,
           gcl->tag, gcl->x, gcl->y);
    printf("a:%d,%d,%d|%d,%d,%d|%d,%d,%d|%d,%d,%d,%d\n",
           s1.tag, s1.x, s1.y, s2.tag, s2.x, s2.y, s3.tag, s3.x, s3.y,
           s_pos.a, s_pos.b, s_pos.c, s_pos.tail);
    printf("au:%d,%d|%d,%d|%d,%d|%d,%d|ad:%d,%d,%d,%d|%d,%ld,%d|%ld,%ld\n",
           u1.s.x, u1.s.y, u2.s.x, u2.s.y, u3.s.x, u3.s.y, wu.u.s.x, wu.u.s.y,
           d1.a, d1.b, d1.c, d1.e, d2.a, d2.d, d2.e, d3.big[0], d3.big[1]);
    printf("auiu:%d,%d|%ld|%d,%d|aarr:%d,%d,%d,%d,%d,%d|cl:%d,%d,%d|ls:%d,%d,%d\n",
           uiu1.p, uiu1.q, uiu2.r, uiu3.p, uiu3.q,
           arr[0].tag, arr[0].x, arr[0].y, arr[1].tag, arr[1].x, arr[1].y,
           cl.tag, cl.x, cl.y, ls.tag, ls.x, ls.y);
    return 0;
}
