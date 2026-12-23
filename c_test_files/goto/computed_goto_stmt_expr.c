// std: gnu17
// Computed goto over GNU local labels inside statement-expression
// macros: every `&&label`, label definition, and computed goto in one
// expansion shares the expansion's span, so resolution must not key
// on spans. `&&` of a local label, a dispatch loop over local
// labels, and an ordinary label interleaved with local ones in one
// expansion are covered too. Results are materialized into variables
// between expansions, as in real macro uses.
#include <stdio.h>

#define PICK(x) ({ __label__ a, b, out_; void *t[] = {&&a, &&b}; int r = 0; goto *t[(x)&1]; a: r = 10; goto out_; b: r = 20; out_: r; })

/* `&&label` on local labels: identity, difference, ternary choice. */
#define ADDRTEST(x) ({ __label__ a, b, done; int r = 0; if (&&a - &&a != 0) r += 1; if (&&b - &&a == 0) r += 2; void *p = (x) ? &&b : &&a; goto *p; a: r += 10; goto done; b: r += 20; done: r; })

/* A dispatch loop over local labels, cycling through them. */
static int dispatch_sum(void) {
    __label__ step0, step1, step2, done;
    void *dispatch[] = {&&step0, &&step1, &&step2};
    int acc = 0;
    int i = 0;
    goto *dispatch[0];
step0:
    acc += 1;
    i++;
    if (i < 6) goto *dispatch[i % 3];
    goto done;
step1:
    acc += 10;
    i++;
    if (i < 6) goto *dispatch[i % 3];
    goto done;
step2:
    acc += 100;
    i++;
    if (i < 6) goto *dispatch[i % 3];
done:
    return acc;
}

/* An ordinary label defined in the same expansion as local labels,
 * referenced with `&&` between them (one use per function). */
#define MIX(x) ({ __label__ loc, done; void *t[] = {&&loc, &&ord}; int r = 0; goto *t[(x)&1]; loc: r = 10; goto done; ord: r = 20; done: r; })
static int use_mix(int x) { return MIX(x); }

int main(void) {
    int s = 0;
    for (int i = 0; i < 3; i++) {
        s += PICK(i);
    }
    int p0 = PICK(0);
    int p1 = PICK(1);
    p0 += PICK(1);
    int a0 = ADDRTEST(0);
    int a1 = ADDRTEST(1);
    int d = dispatch_sum();
    int m0 = use_mix(0);
    int m1 = use_mix(1);
    printf("%d %d %d\n", s, p0, p1);
    printf("%d %d %d\n", a0, a1, d);
    printf("%d %d\n", m0, m1);
    return 0;
}
