/* Brace initializers for automatic structures and unions (N3220 6.7.10):
   positional members, nested aggregates with and without braces (brace
   elision through structs in arrays and arrays in structs), `.member` and
   `[i]` designators mixed, designated continuation, unions (first member,
   or the designated one, which replaces any earlier union initializer),
   `{}` zero initialization, partial lists zero-filling the rest,
   initialization from a structure value, float members, anonymous members,
   and a braced re-initialization of a subobject replacing earlier ones. */
struct point {
    int x, y;
};
struct line {
    struct point a, b;
    char tag;
};
struct mixed {
    char c;
    double d;
    short s[3];
    float f;
    long l;
};
union num {
    int i;
    unsigned char b[4];
    float f;
};
struct anon {
    int kind;
    union {
        int i;
        float f;
    };
    struct {
        int u, v;
    };
};
struct grid {
    int cells[2][3];
    struct point origin;
};

int next(int *calls) {
    return ++*calls;
}

int check(void) {
    struct point p = {1, 2};
    if (p.x != 1 || p.y != 2)
        return 1;
    struct point q = {.y = 5};
    if (q.x != 0 || q.y != 5)
        return 2;
    struct point z = {};
    if (z.x != 0 || z.y != 0)
        return 3;

    struct line l1 = {{1, 2}, {3, 4}, 'a'};
    struct line l2 = {1, 2, 3, 4, 'b'};
    struct line l3 = {.b = {7, 8}, .a.y = 6, 'c'};
    struct line l4 = {.a.x = 1, 2, 3};
    if (l1.b.y != 4 || l2.b.x != 3 || l2.tag != 'b')
        return 4;
    if (l3.a.x != 0 || l3.a.y != 6 || l3.b.y != 8 || l3.tag != 0)
        return 5;
    if (l4.a.y != 2 || l4.b.x != 3 || l4.b.y != 0)
        return 6;

    struct point arr[3] = {{1, 2}, [2] = {5, 6}};
    struct point flat[2] = {1, 2, 3, 4};
    struct point unk[] = {{1, 1}, {2, 2}, 3, 4};
    if (arr[1].x != 0 || arr[2].y != 6 || flat[1].x != 3)
        return 7;
    if (sizeof unk / sizeof unk[0] != 3 || unk[2].y != 4)
        return 8;
    struct point desig[2] = {[1].y = 9, [0] = {.x = 8}};
    if (desig[0].x != 8 || desig[0].y != 0 || desig[1].x != 0 || desig[1].y != 9)
        return 9;

    struct grid g = {{1, 2, 3, 4, 5, 6}, {7, 8}};
    struct grid g2 = {1, 2, 3, 4, 5, 6, 7, 8};
    struct grid g3 = {.cells[1][2] = 6, .origin.y = 9, .cells = {[0][1] = 2}};
    if (g.cells[1][0] != 4 || g.origin.y != 8 || g2.origin.x != 7)
        return 10;
    if (g3.cells[1][2] != 0 || g3.cells[0][1] != 2 || g3.origin.y != 9)
        return 11;

    struct mixed m = {'m', 2.5, {1, 2}, 0.5f, -7};
    if (m.c != 'm' || m.d != 2.5 || m.s[1] != 2 || m.s[2] != 0 || m.f != 0.5f || m.l != -7)
        return 12;
    struct mixed m2 = {.f = 3, .d = 1};
    if (m2.f != 3.0f || m2.d != 1.0 || m2.l != 0)
        return 13;

    union num n1 = {0x01020304};
    union num n2 = {.b = {1, 2}};
    union num n3 = {.i = 0x01020304, .b[0] = 5};
    union num n4 = {.i = 0x01020304, .f = 1.0f};
    if (n1.b[0] != 4 || n2.i != 0x0201 || n3.i != 5 || n4.i != 0x3f800000)
        return 14;

    struct anon a = {1, {2}, {3, 4}};
    struct anon b = {.f = 1.5f, .u = 5, 6};
    struct anon c = {2, 3, 4, 5};
    if (a.i != 2 || a.v != 4 || b.f != 1.5f || b.v != 6 || b.kind != 0)
        return 15;
    if (c.i != 3 || c.u != 4 || c.v != 5)
        return 16;

    struct point src = {10, 20};
    struct line from_values = {src, {.y = src.x}};
    struct line copy = l1;
    struct point list[2] = {src, [1] = src};
    if (from_values.a.y != 20 || from_values.b.y != 10 || copy.b.x != 3 || list[1].x != 10)
        return 17;

    int a2[2][2] = {[0] = {1, 2}, [0] = {3}};
    struct line re = {.a = {1, 2}, .a = {3}};
    if (a2[0][0] != 3 || a2[0][1] != 0 || re.a.x != 3 || re.a.y != 0)
        return 18;

    int calls = 0;
    struct point order = {next(&calls), next(&calls)};
    if (order.x != 1 || order.y != 2)
        return 19;

    const struct point cp = {3, 4};
    struct point cps[] = {cp, cp};
    return cps[1].y - 4;
}

int main(void) {
    return check();
}
