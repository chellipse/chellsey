// std: gnu17
// GNU local labels at the head of a statement expression scope to the
// statement expression, not the enclosing block, so one macro can be
// used repeatedly in a block (and in one expression), nested inside
// other macros, and shadow an enclosing local label of the same name.
#include <stdio.h>

/* The canonical select macro: two uses in one block, one expression. */
#define SEL(x) ({ __label__ a, b, out; int r; if (x) goto a; goto b; a: r = 10; goto out; b: r = 20; out: r; })

/* A macro expanding to two uses of another local-label macro. */
#define WRAP(x) (SEL(x) + SEL(!(x)))

/* Linux-style error handling: jump to a per-expansion failure label. */
#define CHECK_STEP(v) ({ __label__ good, bad; int r = (v); if (r > 0) goto good; r = -1; goto bad; good: r = 100; bad: r; })

/* A statement expression used as a callee. */
static int inc(int x) { return x + 1; }
static int dbl(int x) { return x * 2; }
#define GETFN(x) ({ __label__ a, done; int (*fp)(int); if (x) goto a; fp = inc; goto done; a: fp = dbl; done: fp; })

/* Jumping out of a statement expression to an enclosing local label. */
static int jump_out(int x) {
    __label__ done;
    int r = 0;
    r = ({ if (x) goto done; 42; });
    done:
    return r;
}

/* The inner `a` shadows the function body's local `a`. */
static int shadowed(void) {
    __label__ a;
    int r = ({ __label__ a; goto a; a: 5; });
    goto a;
    a:
    return r + 1;
}

/* Ordinary (function-scope) labels defined by a macro: one use per function. */
#define PLAIN(x) ({ int r; if (x) goto pa; r = 1; goto pd; pa: r = 2; pd: r; })
static int use_plain(int x) { return PLAIN(x); }

int main(void) {
    int sum = 0;
    for (int i = 0; i < 3; i++) {
        sum += SEL(i & 1);
    }
    printf("%d %d\n", SEL(1), SEL(0));
    printf("%d %d %d\n", WRAP(1), WRAP(0), WRAP(1) + WRAP(0));
    printf("%d %d\n", CHECK_STEP(3) + CHECK_STEP(-2), CHECK_STEP(0));
    printf("%d %d\n", GETFN(0)(5), GETFN(1)(5));
    printf("%d %d %d %d %d\n", sum, jump_out(0), jump_out(1), shadowed(), use_plain(0) * 10 + use_plain(1));
    return 0;
}
