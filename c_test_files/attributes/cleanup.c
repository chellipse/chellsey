#include <setjmp.h>
#include <stdio.h>

static int log_buf[64];
static int log_len;

static void record(int v) {
    if (log_len < 64) {
        log_buf[log_len++] = v;
    }
}

static void clean_int(int *p) {
    record(*p);
}

static void clean_void(void *p) {
    record(*(int *)p + 1000);
}

static void clean_const(const int *p) {
    record(*p + 2000);
}

static int clean_nonvoid(int *p) {
    record(*p + 3000);
    return *p * 2;
}

static void clean_varargs(int *p, ...) {
    record(*p + 4000);
}

#if __STDC_VERSION__ < 202311L
static void clean_unproto();
#endif
static void clean_unproto(int *p) {
    record(*p + 5000);
}

static void clean_arr(int (*p)[3]) {
    record((*p)[0] + (*p)[1] + (*p)[2]);
}

static void clean_mut(int *p) {
    record(*p);
    *p = 999;
}

struct Big {
    int a, b, c, d, e;
};

static void clean_big(struct Big *p) {
    record(p->a * 10 + p->e);
    p->a = 888;
}

static int test_return_order(void) {
    int a __attribute__((cleanup(clean_int))) = 1;
    int b __attribute__((__cleanup__(clean_mut))) = 2;
    return a + b;
}

static struct Big test_return_agg(void) {
    struct Big s __attribute__((cleanup(clean_big))) = {3, 4, 5, 6, 7};
    return s;
}

static void test_loops_and_switch(void) {
    for (int i __attribute__((cleanup(clean_int))) = 10; i < 13; i++) {
        int j __attribute__((cleanup(clean_int))) = i * 10;
        if (i == 10) {
            continue;
        }
        if (i == 12) {
            break;
        }
        record(j + 1);
    }

    int w = 0;
    while (w < 2) {
        int x __attribute__((cleanup(clean_int))) = 200 + w;
        w++;
        if (w == 1) {
            continue;
        }
        record(x + 50);
    }

    int d = 0;
    do {
        int x __attribute__((cleanup(clean_int))) = 300 + d;
        d++;
        if (d == 1) {
            continue;
        }
        record(x + 50);
    } while (d < 2);

    switch (1) {
    case 1: {
        int s __attribute__((cleanup(clean_int))) = 401;
        record(s + 1);
        break;
    }
    default:
        break;
    }

    switch (2) {
        int s __attribute__((cleanup(clean_int)));
    case 2:
        s = 402;
        break;
    }
}

static void test_gotos(void) {
    /* goto out of nested blocks */
    {
        int g1 __attribute__((cleanup(clean_int))) = 501;
        {
            int g2 __attribute__((cleanup(clean_int))) = 502;
            goto after_nested;
            (void)g2;
        }
        (void)g1;
    }
after_nested:
    record(599);

    /* backward goto to label before declaration exits cleanup scope */
    int n = 0;
before_decl:;
    int bx __attribute__((cleanup(clean_int))) = 600 + n;
    record(bx + 10);
    if (++n < 2) {
        goto before_decl;
    }

    /* backward goto to label after declaration stays inside cleanup scope */
    int m = 0;
    int ax __attribute__((cleanup(clean_int))) = 700;
after_decl:
    ax++;
    if (++m < 2) {
        goto after_decl;
    }

    /* goto between sibling blocks cleans up source block */
    {
        int s1 __attribute__((cleanup(clean_int))) = 801;
        goto sibling_target;
        (void)s1;
    }
    {
    sibling_target:;
        int s2 __attribute__((cleanup(clean_int))) = 802;
        (void)s2;
    }
}

static int test_stmt_exprs(void) {
    int r1 = ({
        int x __attribute__((cleanup(clean_mut))) = 42;
        x;
    });
    struct Big r2 = ({
        struct Big b __attribute__((cleanup(clean_big))) = {1, 2, 3, 4, 5};
        b;
    });
    ({
        int v __attribute__((cleanup(clean_int))) = 900;
        (void)v;
    });
    return r1 + r2.a;
}

static void test_forms(int n) {
    /* specifier placement applies to all declarators */
    int __attribute__((cleanup(clean_int))) p1 = 11, p2 = 12;
    (void)p1;
    (void)p2;

    /* C23-style gnu:: prefix, __auto_type, multiple cleanups (last wins) */
    [[gnu::cleanup(clean_void)]] int cv = 13;
    int cc __attribute__((cleanup(clean_const))) = 14;
    int cn __attribute__((cleanup(clean_nonvoid))) = 15;
    int cva __attribute__((cleanup(clean_varargs))) = 16;
    int cu __attribute__((cleanup(clean_unproto))) = 17;
    int arr[3] __attribute__((cleanup(clean_arr))) = {1, 2, 3};
    __auto_type au __attribute__((cleanup(clean_int))) = 18;
    int multi __attribute__((cleanup(clean_void), cleanup(clean_int))) = 19;
    int vla[n] __attribute__((cleanup(clean_void)));
    vla[0] = 20;
    (void)cv;
    (void)cc;
    (void)cn;
    (void)cva;
    (void)cu;
    (void)arr;
    (void)au;
    (void)multi;
}

/* Kernel guard() / scoped_guard() idiom */
struct mutex {
    int locked;
};

static void mutex_lock(struct mutex *m) {
    m->locked++;
    record(10000 + m->locked);
}

static void mutex_unlock(struct mutex **mp) {
    if (*mp) {
        record(20000 + (*mp)->locked);
        (*mp)->locked--;
    }
}

#define guard_mutex(m) \
    struct mutex *__guard_m __attribute__((cleanup(mutex_unlock))) = (mutex_lock(m), (m))

#define scoped_guard_mutex(m) \
    for (struct mutex *__sg __attribute__((cleanup(mutex_unlock))) = (mutex_lock(m), (m)), \
         *__done = 0; \
         !__done; __done = (struct mutex *)1)

static int kernel_guard_fn(struct mutex *m, int early) {
    guard_mutex(m);
    (void)__guard_m;
    if (early == 1) {
        return 7;
    }
    scoped_guard_mutex(m) {
        if (early == 2) {
            return 9;
        }
        record(15000 + m->locked);
    }
    return m->locked;
}

/* cleanup attribute before the declarator name (`int * __attr__ v`)
   applies to v exactly as the trailing position does */
static void clean_intptr(int **p) {
    record(**p + 6000);
}

static void test_prename_position(void) {
    int target = 42;
    {
        int * __attribute__((cleanup(clean_intptr))) v = &target;
        goto prenamed;
        (void)v;
    }
prenamed:
    record(6999);
}

/* longjmp does not run cleanups */
static jmp_buf jb;
static void do_longjmp(void) {
    int x __attribute__((cleanup(clean_int))) = 7777;
    (void)x;
    longjmp(jb, 1);
}

int main(void) {
    int r = test_return_order();
    struct Big b = test_return_agg();
    test_loops_and_switch();
    test_gotos();
    test_prename_position();
    int se = test_stmt_exprs();
    test_forms(4);

    struct mutex m = {0};
    int g0 = kernel_guard_fn(&m, 0);
    int g1 = kernel_guard_fn(&m, 1);
    int g2 = kernel_guard_fn(&m, 2);

    if (setjmp(jb) == 0) {
        do_longjmp();
    }

    printf("r=%d b=%d se=%d g=%d,%d,%d locked=%d n=%d\n", r, b.a, se, g0, g1, g2, m.locked,
           log_len);
    for (int i = 0; i < log_len; i++) {
        printf("%d%c", log_buf[i], i + 1 == log_len ? '\n' : ' ');
    }
    return 0;
}
