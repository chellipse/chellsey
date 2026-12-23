// std: gnu17
// GNU vectors as struct/union members and array elements: layout
// (size/alignment/offsets), nested and designated initializers,
// whole-object assignment, member subscripts.

#include <stddef.h>

typedef int v4i __attribute__((vector_size(16)));
typedef int v8i __attribute__((vector_size(32)));
typedef float v4f __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));

struct S1 {
    v4i v;
    int x;
};
struct S2 {
    char c;
    v4i v;
};
struct S3 {
    v8i v;
    char c;
};
struct Inner {
    v4f f;
    double d;
};
struct Outer {
    int tag;
    struct Inner in;
    v2d dv;
};
union U {
    v4i v;
    int i[4];
};

static struct S1 glob = {{9, 8, 7, 6}, 5};

static int take_s3(struct S3 s) { return s.v[7] + s.c; }
static int take_outer(struct Outer o) { return o.tag + (int)o.in.f[2] + (int)o.dv[1]; }

int main(void) {
    if (sizeof(struct S1) != 32 || _Alignof(struct S1) != 16) return 1;
    if (offsetof(struct S1, x) != 16) return 2;
    if (sizeof(struct S2) != 32 || offsetof(struct S2, v) != 16) return 3;
    if (sizeof(struct S3) != 64 || _Alignof(struct S3) != 16) return 4;
    if (offsetof(struct S3, c) != 32) return 5;
    if (sizeof(union U) != 16 || _Alignof(union U) != 16) return 6;

    struct S1 s = {{1, 2, 3, 4}, 42};
    if (s.v[2] != 3 || s.x != 42) return 7;
    s.v[1] = 99;
    if (s.v[1] != 99) return 8;
    s.v[3] += 100;
    if (s.v[3] != 104) return 9;
    s.x = s.v[0] + s.v[3];
    if (s.x != 105) return 10;

    struct S1 t = s;
    if (t.v[1] != 99 || t.x != 105) return 11;
    t = glob;
    if (t.v[0] != 9 || t.v[3] != 6 || t.x != 5) return 12;

    struct S2 s2 = {65, {7, 8, 9, 10}};
    if (s2.c != 65 || s2.v[2] != 9) return 13;

    struct Outer o = {3, {{1.0f, 2.0f, 4.0f, 8.0f}, 5.0}, {6.0, 7.0}};
    if (o.tag != 3 || o.in.f[3] != 8.0f || o.in.d != 5.0 || o.dv[0] != 6.0) return 14;
    if (take_outer(o) != 3 + 4 + 7) return 15;
    o.in.f[1] = 20.0f;
    if (o.in.f[1] != 20.0f) return 16;

    struct S3 s3 = {{1, 2, 3, 4, 5, 6, 7, 8}, 100};
    if (s3.v[7] != 8 || s3.c != 100) return 17;
    if (take_s3(s3) != 108) return 18;
    s3.v[0] = -1;
    if (s3.v[0] != -1) return 19;

    union U u;
    u.v = (v4i){5, 6, 7, 8};
    if (u.v[2] != 7) return 20;
    u.i[1] = 60;
    if (u.v[1] != 60) return 21;

    /* arrays of vectors */
    v4i arr[3] = {{1, 2, 3, 4}, {5, 6, 7, 8}, {9, 10, 11, 12}};
    if (sizeof(arr) != 48) return 22;
    if (arr[1][2] != 7 || arr[2][0] != 9) return 23;
    arr[2][3] += 100;
    if (arr[2][3] != 112) return 24;
    v4i one = arr[0] + arr[1];
    if (one[0] != 6 || one[3] != 12) return 25;

    /* array of structs holding vectors */
    struct S1 many[2] = {{{1, 1, 1, 1}, 10}, {{2, 2, 2, 2}, 20}};
    if (many[1].v[3] != 2 || many[0].x + many[1].x != 30) return 26;
    many[0].v = many[1].v;
    if (many[0].v[0] != 2) return 27;

    /* designated initializers */
    struct S1 d = {.x = 77, .v = {4, 3, 2, 1}};
    if (d.x != 77 || d.v[0] != 4 || d.v[3] != 1) return 28;
    struct Outer od = {.dv = {1.5, 2.5}, .tag = 9, .in = {{3.0f}, 4.0}};
    if (od.tag != 9 || od.dv[1] != 2.5 || od.in.f[0] != 3.0f || od.in.f[1] != 0.0f) return 29;

    /* compound literals of struct/vector type */
    struct S1 cl = (struct S1){{10, 20, 30, 40}, 50};
    if (cl.v[2] != 30 || cl.x != 50) return 30;
    if (((struct S1){{1, 2, 3, 4}, 5}).v[1] != 2) return 31;

    /* partial vector member init zero-fills the rest */
    struct S1 pz = {{7}, 1};
    if (pz.v[0] != 7 || pz.v[1] != 0 || pz.v[3] != 0) return 32;
    return 0;
}
