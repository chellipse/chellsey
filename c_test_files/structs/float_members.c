/* Floating members: layout, member access and updates, and structures
   with SSE eightbytes passed and returned by value — all-SSE records in
   xmm registers, mixed INTEGER+SSE records split across register files,
   floats packed two to an eightbyte, and records falling back to the
   stack when the SSE registers run out. */

struct vec2 {
    double x, y;
};
struct ffi {
    float a, b;
    int c;
};
struct ld {
    long tag;
    double v;
};
struct dl {
    double v;
    int tag;
};
struct f3 {
    float x, y, z;
};
struct big {
    double d[3];
};
union fu {
    float f;
    unsigned u;
};

static_assert(sizeof(struct ffi) == 12 && sizeof(struct dl) == 16);
static_assert(__builtin_offsetof(struct ld, v) == 8);

struct vec2 add(struct vec2 a, struct vec2 b) {
    a.x += b.x;
    a.y += b.y;
    return a;
}

struct ffi scale(struct ffi s, float k) {
    s.a *= k;
    s.b *= k;
    s.c += 1;
    return s;
}

struct ld bump(struct ld r) {
    r.tag++;
    r.v *= 2.0;
    return r;
}

struct dl swap_dl(struct dl r) {
    r.v = -r.v;
    r.tag = r.tag * 3;
    return r;
}

struct f3 cross(struct f3 a, struct f3 b) {
    struct f3 r;
    r.x = a.y * b.z - a.z * b.y;
    r.y = a.z * b.x - a.x * b.z;
    r.z = a.x * b.y - a.y * b.x;
    return r;
}

double big_sum(struct big b) {
    return b.d[0] + b.d[1] + b.d[2];
}

// six doubles fill xmm0-xmm5, `v` takes xmm6-xmm7, `w` finds none left
double crowded(double a, double b, double c, double d, double e, double f,
               struct vec2 v, struct vec2 w, int k) {
    return a + b + c + d + e + f + v.x * 10 + v.y * 100 + w.x * 1000 + w.y * 10000 + k;
}

int main(void) {
    struct vec2 p;
    p.x = 1.5;
    p.y = -2.25;
    struct vec2 q = add(p, p);
    if (q.x != 3.0 || q.y != -4.5)
        return 1;

    struct ffi s;
    s.a = 1.0f;
    s.b = 0.5f;
    s.c = 7;
    struct ffi t = scale(s, 4.0f);
    if (t.a != 4.0f || t.b != 2.0f || t.c != 8 || s.a != 1.0f)
        return 2;

    struct ld r;
    r.tag = 41;
    r.v = 0.125;
    struct ld r2 = bump(r);
    if (r2.tag != 42 || r2.v != 0.25)
        return 3;

    struct dl d;
    d.v = 3.5;
    d.tag = 5;
    if (swap_dl(d).v != -3.5 || swap_dl(d).tag != 15)
        return 4;

    struct f3 i, j;
    i.x = 1;
    i.y = 0;
    i.z = 0;
    j.x = 0;
    j.y = 1;
    j.z = 0;
    struct f3 k = cross(i, j);
    if (k.x != 0.0f || k.y != 0.0f || k.z != 1.0f)
        return 5;

    struct big b;
    b.d[0] = 0.5;
    b.d[1] = 1.5;
    b.d[2] = 2.0;
    if (big_sum(b) != 4.0)
        return 6;

    struct vec2 w;
    w.x = 2;
    w.y = 3;
    if (crowded(1, 2, 3, 4, 5, 6, p, w, 9) != 21 + 15 - 225 + 2000 + 30000 + 9)
        return 7;

    union fu u;
    u.f = 1.0f;
    if (u.u != 0x3f800000u)
        return 8;

    struct vec2 arr[3];
    for (int n = 0; n < 3; n++) {
        arr[n].x = n * 0.5;
        arr[n].y = arr[n].x * arr[n].x;
    }
    struct vec2 *pa = &arr[2];
    pa->y += 1.0;
    if (arr[2].y != 2.0 || (arr[1].x + pa->x) / 2 != 0.75)
        return 9;
    return t.c + 92;
}
