// std: gnu17
// Two computed gotos in one function with a value live across the
// second: each indirect goto's successors must be only the labels its
// target can hold (a value computed by the first expansion must not
// be bypassable by a spurious edge from the second goto, or vice
// versa), including when a call (inlined at -O2) shifts block
// numbering between the label addresses and their blocks.
#include <stdio.h>

#define PICK(x) ({ __label__ a, b, out_; void *t[] = {&&a, &&b}; int r = 0; goto *t[(x)&1]; a: r = 10; goto out_; b: r = 20; out_: r; })

static void fill(void) {}

/* Hand-written: pointer variables filled by a ternary and by if/else. */
static int hand(int x) {
    __label__ a, b, c, d, done;
    void *p = x & 1 ? &&b : &&a;
    void *q;
    int r = 0;
    goto *p;
a:  r += 1; goto after_p;
b:  r += 2;
after_p:
    if (x & 1) q = &&d; else q = &&c;
    int live = x + 40;
    goto *q;
c:  r += 10; goto done;
d:  r += 20;
done:
    return r + live;
}

/* A static dispatch table used by two gotos, live temp between them. */
static int static_tab(int x) {
    __label__ a, b, c, d, done;
    static void *const t[] = {&&a, &&b, &&c, &&d};
    int r = 0;
    goto *t[x & 1];
a:  r += 1; goto mid;
b:  r += 2;
mid:
    ;
    int live = 40 + x;
    goto *t[2 + (x & 1)];
c:  r += 10; goto done;
d:  r += 20;
done:
    return r + live;
}

/* Direct `goto *&&a`, then through a pointer to a table. */
static int direct(int x) {
    __label__ a, c, d, done;
    void *t[] = {&&c, &&d};
    void **pp = t;
    int r = 0;
    goto *&&a;
a:  r += 3; goto mid;
mid:
    ;
    int live = x + 1;
    goto *pp[x & 1];
c:  r += 10; goto done;
d:  r += 20;
done:
    return r + live;
}

/* A call before the computed goto (inlined at -O2, shifting blocks). */
static int after_call(void) {
    __label__ a, b, done;
    void *t[] = {&&a, &&b};
    int r = 0;
    fill();
    goto *t[1];
a:  r += 1; goto done;
b:  r += 2; goto done;
done:
    return r;
}

/* A pointer reassigned inside the loop reaches the goto at its top
 * on later iterations (by a backward goto and by `continue`): both
 * labels are successors. */
static int loop_carried(int n) {
    __label__ a, b, done;
    void *p = &&b;
    int r = 0;
    int i = 0;
top:
    if (i >= n) goto done;
    goto *p;
a:  r += 1; i++; p = &&b; goto top;
b:  r += 10; i++; p = &&a; goto top;
done:
    return r;
}

static int loop_carried_while(int n) {
    __label__ a, b;
    void *p = &&b;
    int r = 0;
    int i = 0;
    while (i < n) {
        goto *p;
    a:  r += 1; i++; p = &&b; continue;
    b:  r += 10; i++; p = &&a;
    }
    return r;
}

int main(void) {
    printf("%d %d\n", PICK(0), PICK(1));
    printf("%d %d\n", hand(0), hand(1));
    printf("%d %d\n", static_tab(0), static_tab(1));
    printf("%d %d\n", direct(0), direct(1));
    int a = PICK(0);
    fill();
    int b = PICK(1);
    printf("%d %d %d\n", a, b, after_call());
    printf("%d %d %d %d\n", loop_carried(0), loop_carried(1), loop_carried(4), loop_carried_while(4));
    return 0;
}
