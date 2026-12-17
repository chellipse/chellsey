// Complex objects in every kind of storage and access path: arrays and
// pointer arithmetic over them, variable length arrays, compound
// literals, statement expressions, volatile and thread-local objects,
// structure copies, and evaluation order of their operands.
#include <stdio.h>
#include <string.h>

typedef double _Complex dc;
typedef float _Complex fc;

static void show(const char *what, dc z) {
    printf("%s: %a %a\n", what, __real__ z, __imag__ z);
}

struct Rec {
    char tag;
    fc f;
    dc d[2];
};

static _Thread_local dc tls = 1.0 + 1.0i;
static volatile dc vol = 2.0 - 2.0i;
static int order;

static dc mark(int n, dc z) {
    order = order * 10 + n;
    return z;
}

static dc sum(const dc *p, int n) {
    dc s = 0;
    for (const dc *q = p; q < p + n; q++)
        s += *q;
    return s;
}

static void fill(int n, dc out[n]) {
    for (int i = 0; i < n; i++)
        out[i] = i + (n - i) * 1.0i;
}

int main(void) {
    dc arr[4] = {1, 2.0i, 3 + 3.0i, -1};
    show("sum", sum(arr, 4));
    dc *p = &arr[1];
    show("p[1]", p[1]);
    show("*(p+2)", *(p + 2));
    printf("diff: %td\n", &arr[3] - p);
    p[-1] *= 2.0i;
    show("arr[0]", arr[0]);
    (*p)++;
    show("arr[1]", arr[1]);

    int n = 3;
    dc vla[n];
    fill(n, vla);
    for (int i = 0; i < n; i++)
        show("vla", vla[i]);
    printf("sizeof vla: %zu\n", sizeof vla);

    show("literal", (dc){4.0 - 1.0i});
    dc *lp = (dc[]){1.0i, 2.0i};
    show("literal array", lp[0] + lp[1]);
    fc lf = (fc){0.5f};
    printf("literal fc: %a %a\n", (double)__real__ lf, (double)__imag__ lf);

    dc se = ({
        dc t = arr[2];
        t * 2;
    });
    show("stmt expr", se);
    show("comma", (arr[0] = 5, arr[0] + 1.0i));
    dc a = 1, b = 2.0i;
    int k = 1;
    show("cond lvalue", *(k ? &a : &b));
    show("cond", k ? a : b);

    show("tls", tls);
    tls += 1.0i;
    show("tls+", tls);
    show("vol", vol);
    vol = vol * 2;
    __imag__ vol = 0.5;
    show("vol*2", vol);

    struct Rec r = {'x', 1.5f + 2.5fi, {1.0i, 2.0}}, s;
    s = r;
    s.d[1] -= 1.0i;
    printf("rec: %c %a %a\n", s.tag, (double)__real__ s.f, (double)__imag__ s.f);
    show("rec.d[0]", s.d[0]);
    show("rec.d[1]", s.d[1]);
    show("orig.d[1]", r.d[1]);
    struct Rec c;
    memcpy(&c, &s, sizeof c);
    show("memcpy", c.d[1]);
    printf("sizes: %zu %zu %zu\n", sizeof r, sizeof r.f, sizeof r.d);

    static dc counter;
    for (int i = 0; i < 3; i++)
        counter += mark(i + 1, i * 1.0i) + mark(i + 4, 1);
    show("counter", counter);
    printf("order: %d\n", order);
    return 0;
}
