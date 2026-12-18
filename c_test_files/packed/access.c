/* Members of packed records live at unaligned offsets: loads, stores,
   compound assignment and increments through the record, through a
   pointer and through an array of them; whole-record copies; automatic
   and static initializers; records passed, returned and taken as
   variadic arguments by value (an unaligned member makes a small record
   class MEMORY). A member's address is only ever handled as bytes. */
#include <stdarg.h>
#include <string.h>
int printf(const char *, ...);

struct __attribute__((packed)) mix {
    char c;
    int i;
    short s;
    long l;
    double d;
    float f;
    long double ld;
    char *p;
    unsigned char u;
};

struct __attribute__((packed)) small {
    char c;
    short s;
};

struct __attribute__((packed)) pair {
    char tag;
    double d;
};

struct __attribute__((packed)) aligned_in_place {
    short a;
    short b;
    int i;
};

struct holder {
    char c;
    struct small sm;
    int tail __attribute__((packed));
};

static struct mix g = { 'g', -123456, 321, -9000000000L, 2.5, -0.75f, 1.25L, 0, 200 };
static struct small gs[3] = { { 1, -2 }, { 3, 4 }, { 5, -6 } };

static void show_mix(const char *what, const struct mix *m) {
    printf("%s: %d %d %d %ld %.3f %.3f %.3Lf %d %u\n", what, m->c, m->i, m->s, m->l, m->d,
           (double)m->f, m->ld, m->p == 0, m->u);
}

static struct small make_small(char c, short s) {
    struct small r = { c, s };
    return r;
}

static int sum_small(struct small a, int k, struct small b) {
    return a.c + 10 * a.s + 100 * k + 1000 * b.c + 10000 * b.s;
}

static struct pair twice(struct pair p) {
    p.tag++;
    p.d *= 2;
    return p;
}

static struct aligned_in_place swap(struct aligned_in_place v) {
    struct aligned_in_place r = { v.b, v.a, -v.i };
    return r;
}

static double take(int n, ...) {
    va_list ap;
    va_start(ap, n);
    double t = 0;
    for (int k = 0; k < n; k++) {
        struct pair p = va_arg(ap, struct pair);
        struct small s = va_arg(ap, struct small);
        t = t * 10 + p.tag + p.d + s.c + s.s;
    }
    va_end(ap);
    return t;
}

int main(void) {
    printf("%zu %zu %zu %zu %zu\n", sizeof(struct mix), sizeof(struct small),
           sizeof(struct pair), sizeof(struct aligned_in_place), sizeof(struct holder));
    show_mix("static", &g);

    struct mix m = { 'm', 7, -8, 9, -10.5, 11.25f, -12.5L, &m.c, 13 };
    show_mix("auto", &m);
    m.i += 1000;
    m.s *= -3;
    m.l <<= 4;
    m.d /= 4;
    m.f -= 1;
    m.ld *= m.d;
    m.u += 100;
    m.i++;
    --m.s;
    show_mix("updated", &m);
    printf("%d\n", m.p == &m.c);

    struct mix copy = m;
    copy.i = -copy.i;
    show_mix("copy", &copy);
    show_mix("original", &m);
    g = copy;
    show_mix("assigned", &g);

    struct mix *pm = &m;
    pm->l = pm->i + pm->s;
    pm->ld = pm->ld - pm->f;
    show_mix("through pointer", pm);

    struct small arr[4];
    for (int k = 0; k < 4; k++) {
        arr[k].c = (char)(k * 3);
        arr[k].s = (short)(k * -1000);
    }
    for (int k = 0; k < 4; k++)
        arr[k].s += gs[k % 3].s;
    for (int k = 0; k < 4; k++)
        printf("%d:%d ", arr[k].c, arr[k].s);
    printf("\n");

    /* a member's bytes, through its address as bytes */
    unsigned char bytes[sizeof m.i];
    memcpy(bytes, (char *)&m + __builtin_offsetof(struct mix, i), sizeof bytes);
    int back;
    memcpy(&back, bytes, sizeof back);
    printf("%d\n", back == m.i);
    int nine = 99999;
    memcpy((char *)&m + __builtin_offsetof(struct mix, i), &nine, sizeof nine);
    printf("%d\n", m.i);

    struct holder h = { 'h', { 'i', -300 }, 77777 };
    h.sm.s -= 1;
    h.tail *= 2;
    printf("%d %d %d %d\n", h.c, h.sm.c, h.sm.s, h.tail);

    struct small a = make_small(4, -5);
    printf("%d %d\n", a.c, a.s);
    printf("%d\n", sum_small(a, 6, make_small(1, 2)));
    struct pair p = { 'p', 1.5 };
    struct pair q = twice(twice(p));
    printf("%c %.2f\n", q.tag, q.d);
    struct aligned_in_place v = { 1, 2, 3 };
    v = swap(v);
    printf("%d %d %d\n", v.a, v.b, v.i);
    printf("%.2f\n", take(2, p, a, q, gs[2]));
    return 0;
}
