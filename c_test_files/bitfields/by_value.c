/* Structures with bit-fields passed and returned by value (psABI §3.2.3):
   each eightbyte classifies by what it holds, a bit-field's bytes (named
   or not) counting as INTEGER. */
int printf(const char *, ...);

struct small { unsigned a:3; int b:13; unsigned short c; };
struct two { long x; unsigned y:7, z:20; };
struct fl { float f; unsigned tag:8; };
struct pad { float f; int :8; };
struct dbl { double d; int k:4; };
struct big { int a:5; long b; long c; unsigned d:31; };
union u { unsigned bits:12; float f; };

static struct small make_small(int a, int b, int c) {
    struct small s = {a, b, c};
    return s;
}

static int use_small(struct small s) { return s.a * 10000 + s.b * 10 + s.c; }

static struct two bump_two(struct two t) {
    t.x += 1;
    t.y += 1;
    t.z -= 1;
    return t;
}

static float use_fl(struct fl v) { return v.f + v.tag; }

static struct fl make_fl(float f, unsigned tag) {
    struct fl v = {f, tag};
    return v;
}

static float use_pad(struct pad p) { return p.f * 2; }

static double use_dbl(struct dbl d, int extra) { return d.d + d.k + extra; }

static struct big flip(struct big b) {
    struct big r = {-b.a, b.c, b.b, b.d ^ 0x7FFFFFFF};
    return r;
}

static unsigned use_u(union u v) { return v.bits; }

static long many(struct small a, struct two b, struct fl c, struct big d, struct small e) {
    return a.b + b.z + c.tag + d.d + e.a;
}

int main(void) {
    struct small s = make_small(5, -4000, 65535);
    printf("%u %d %u %d\n", s.a, s.b, s.c, use_small(s));
    struct two t0 = {41, 127, 1};
    struct two t = bump_two(t0);
    printf("%ld %u %u\n", t.x, t.y, t.z);
    printf("%.2f\n", use_fl(make_fl(1.5f, 200)));
    struct pad p = {3.25f};
    printf("%.2f\n", use_pad(p));
    struct dbl d = {0.5, -3};
    printf("%.2f\n", use_dbl(d, 10));
    struct big b0 = {7, 100, 200, 12345};
    struct big b = flip(b0);
    printf("%d %ld %ld %u\n", b.a, b.b, b.c, b.d);
    union u v = {.bits = 4095};
    printf("%u\n", use_u(v));
    printf("%ld\n", many(s, t, make_fl(0, 9), b, make_small(3, 0, 0)));
    return 0;
}
