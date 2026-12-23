/* GNU statement expressions `({ ...; expr; })`: value yielding, void yielding,
   scoping/shadowing, nesting, loops/switches inside, break/continue/return/goto
   out of them, internal goto, array decay, and unevaluated sizeof. */

#define MAX(a, b) ({ \
    int _a = (a);    \
    int _b = (b);    \
    _a > _b ? _a : _b; \
})

struct point { int x; int y; };
struct point make_point(int x, int y) { struct point p = {x, y}; return p; }

int early_ret(int x) {
    int v = ({
        if (x < 0) return -1;
        x * 3;
    });
    return v + 1;
}

int main(void) {
    int fails = 0;

    /* Basic value-yielding statement expressions and MAX macro */
    int side = 0;
    int m = MAX(++side, 2);
    if (m != 2 || side != 1) fails += 1;
    m = MAX(++side + 10, 5);
    if (m != 12 || side != 2) fails += 2;

    /* Scoping and shadowing */
    int x = 100;
    int y = ({
        int x = 20;
        typedef int my_t;
        my_t z = x + 5;
        z;
    });
    if (x != 100 || y != 25) fails += 4;

    /* Nesting and binary expressions */
    int nested = ({
        int a = ({ int t = 3; t * 4; });
        int b = ({ int t = 5; t + 2; });
        a + b;
    });
    if (nested != 19) fails += 8;

    /* Void-yielding statement expressions */
    int count = 0;
    ({ });
    ({ count += 1; int tmp = 2; (void)tmp; });
    ({ if (count == 1) count += 2; });
    ({ count += 4; {} });
    if (count != 7) fails += 16;

    /* Labeled final expression yields its value */
    int lv = ({
        int r = 10;
        goto skip;
        r = 99;
    skip:
        r + 5;
    });
    if (lv != 15) fails += 32;

    /* Control flow OUT of statement expressions: return */
    if (early_ret(-5) != -1) fails += 64;
    if (early_ret(4) != 13) fails += 128;

    /* break and continue out of statement expressions inside a loop */
    int sum = 0;
    for (int i = 0; i < 10; i++) {
        sum += ({
            if (i == 2) continue;
            if (i == 5) break;
            i;
        });
    }
    /* i = 0, 1, 3, 4 => sum = 8 */
    if (sum != 8) fails += 256;

    /* break out of statement expression inside a switch */
    int sw = 0;
    switch (1) {
    case 1:
        ({ sw = 42; break; });
        sw = 99;
    default:
        sw = 77;
    }
    if (sw != 42) fails += 512;

    /* switch completely inside a statement expression */
    int sw2 = ({
        int res = 0;
        switch (2) {
        case 1: res = 10; break;
        case 2: res = 20; break;
        default: res = 30; break;
        }
        res;
    });
    if (sw2 != 20) fails += 1024;

    /* goto OUT of statement expression and OUT of nested statement expression */
    int g = 0;
    int unused = ({
        g = 11;
        goto after_se;
        99;
    });
    (void)unused;
    g = 99;
after_se:
    if (g != 11) fails += 2048;

    int g2 = ({
        int r = 0;
        ({
            r = 77;
            goto outer_se;
        });
        r = 88;
    outer_se:
        r;
    });
    if (g2 != 77) fails += 4096;

    /* Array decays in statement expression result; sizeof is unevaluated */
    int arr[5];
    if (sizeof(({ arr; })) != sizeof(int *)) fails += 1;
    int s_cnt = 0;
    if (sizeof(({ ++s_cnt; 1L; })) != sizeof(long) || s_cnt != 0) fails += 1;

    /* A statement expression whose value is a struct */
    struct point base = {10, 20};
    struct point moved = ({ struct point t = {base.x + 1, base.y + 2}; t; });
    if (moved.x != 11 || moved.y != 22) fails += 1;
    struct point made = ({ make_point(3, 4); });
    if (made.x != 3 || made.y != 4) fails += 1;
    if (({ base; }).y != 20) fails += 1;

    /* Lvalue statement expressions: a single-expression statement
       expression whose tail is an lvalue is itself an lvalue (gcc);
       with leading statements it is a value only (see errors). */
    {
        int v = 2;
        ({ v; }) = 7;
        if (v != 7) fails += 1;
        ({ v; }) += 3;
        if (v != 10) fails += 2;
        ++({ v; });
        if (v != 11) fails += 4;
        int *p = &({ v; });
        *p = 9;
        if (v != 9) fails += 8;
        int arr[3] = {10, 20, 30};
        ({ arr; })[1] = 99;
        if (arr[1] != 99) fails += 16;
        struct point pt = {1, 2};
        ({ pt; }).x = 42;
        if (pt.x != 42) fails += 32;
        struct point *pp = &pt;
        ({ pp; })->y = 43;
        if (pt.y != 43) fails += 64;
    }

    return fails;
}
