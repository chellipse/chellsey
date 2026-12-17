/* C17 variably modified type edge cases: block-scope VLA typedefs
   re-evaluated per entry and `sizeof` of them, pointer-to-VLA
   compatibility and composite types, `_Generic` with VM controlling
   expressions, conditional operators on VM pointers, VLAs of structs,
   `goto` out of nested VLA scopes, `longjmp` across VLA frames,
   recursion with VLAs, `const restrict static` VLA parameters,
   `va_arg` with pointer-to-VLA, compound literals of pointer-to-VLA,
   and block-scope `static` pointers to VLAs. */
#include <setjmp.h>
#include <stdarg.h>
int printf(const char *, ...);

struct Item {
    long id;
    short tag;
    unsigned flags : 5;
    double weight;
};

static jmp_buf jb;

static void f_compat(int n, int (*p)[n]);
static void f_compat(int n, int (*p)[*]);
static void f_compat(int n, int (*p)[]);
static void f_compat(int n, int (*p)[n]) {
    p[0][n - 1] += 7;
}

static int f_qual_params(int n, int m, int a[const restrict static n][m]) {
    int s = 0;
    for (int i = 0; i < n; i++)
        for (int j = 0; j < m; j++)
            s += a[i][j];
    return s;
}

static int f_qual_params_alt(int n, int a[static const restrict n]) {
    int s = 0;
    for (int i = 0; i < n; i++)
        s += a[i] * (i + 1);
    return s;
}

static long test_typedef_loop(void) {
    long total = 0;
    for (int k = 1; k <= 5; k++) {
        typedef int row[k + 1];
        int m = k + 1;
        k += 50;
        row a;
        a[m - 1] = m * 3;
        total += (long)sizeof(row) + (long)sizeof a + a[m - 1];
        k -= 50;
    }
    return total;
}

static long test_compat_and_cond(int n) {
    int a[2][n];
    int b[2][4];
    for (int i = 0; i < 2; i++) {
        for (int j = 0; j < n; j++) {
            a[i][j] = i * 10 + j + 1;
            b[i][j] = i * 100 + j + 1;
        }
    }
    int (*pv)[n] = a;
    int (*pf)[4] = b;
    int (*pi)[] = a;
    f_compat(n, pv);
    int v1 = (1 ? pv : pf)[1][3];
    int v2 = (0 ? pv : pf)[1][3];
    int v3 = (1 ? pv : pi)[0][n - 1];
    int v4 = (0 ? pi : pv)[0][n - 1];
    long s1 = (long)sizeof(*(1 ? pf : pv));
    long s2 = (long)sizeof(*(1 ? pv : pf));
    int g1 = _Generic(pv, int (*)[4]: 1, default: 0);
    int g2 = _Generic(pv, int (*)[]: 2, default: 0);
    int g3 = _Generic(a, int (*)[4]: 3, default: 0);
    return (long)v1 + v2 + v3 + v4 + s1 + s2 + g1 + g2 + g3;
}

static long test_structs(int n) {
    struct Item items[n];
    for (int i = 0; i < n; i++) {
        items[i].id = (long)(i + 1) * 100;
        items[i].tag = (short)(i - 1);
        items[i].flags = (unsigned)(i & 31);
        items[i].weight = i * 0.5;
    }
    struct Item mat[2][n];
    mat[1][n - 1] = items[n - 1];
    struct Item last = mat[1][n - 1];
    return (long)sizeof items + last.id + last.tag + (long)last.flags
        + (long)(last.weight * 10.0);
}

static long test_nested_goto(void) {
    long total = 0;
    for (int iter = 0; iter < 5000; iter++) {
        int n = 16 + (iter & 7);
        int a[n];
        a[0] = iter;
        {
            int b[n * 2];
            b[0] = a[0] + 1;
            {
                int c[n * 3];
                c[0] = b[0] + 1;
                if ((iter & 3) == 0)
                    goto out_all;
                if ((iter & 3) == 1)
                    goto out_two;
                if ((iter & 3) == 2)
                    goto out_one;
                total += c[0];
            }
        out_one:
            total += b[0];
        }
    out_two:
        total += a[0];
    out_all:;
    }
    return total;
}

static void jump_deep(int depth, int n) {
    int a[n + depth];
    for (int i = 0; i < n + depth; i++)
        a[i] = depth * 10 + i;
    if (depth == 0)
        longjmp(jb, a[n - 1] + 1);
    jump_deep(depth - 1, n);
}

static long test_longjmp_and_rec(int n) {
    int r1 = setjmp(jb);
    if (r1 == 0)
        jump_deep(8, n);

    volatile int stage = 0;
    int a[n];
    for (int i = 0; i < n; i++)
        a[i] = i + 5;
    int r2 = setjmp(jb);
    if (r2 == 0) {
        stage = 1;
        int b[n * 2];
        b[0] = a[n - 1];
        longjmp(jb, b[0]);
    }
    return (long)r1 + r2 + stage + a[0] + a[n - 1];
}

static long rec_2d(int n, int d) {
    int a[n][d];
    for (int i = 0; i < n; i++)
        for (int j = 0; j < d; j++)
            a[i][j] = i + j + d;
    long sub = d > 1 ? rec_2d(n, d - 1) : 0;
    return sub + a[n - 1][d - 1] + (long)sizeof a;
}

static int take_va_vla(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int (*p)[n] = va_arg(ap, int (*)[n]);
    va_end(ap);
    return p[1][n - 1];
}

static int static_vm_ptr(int n, int a[][n], int store) {
    static int (*saved)[n] = 0;
    if (store)
        saved = a;
    return saved[1][n - 1];
}

static int test_va_cl_static(void) {
    int n = 4;
    int a[2][n];
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < n; j++)
            a[i][j] = i * 10 + j + 1;

    int v_va = take_va_vla(n, a);

    int m = n;
    int (**pp)[n] = (int (*[1])[m++]){ &a[1] };
    int v_cl = (**pp)[n - 1] + m;

    int v_st1 = static_vm_ptr(n, a, 1);
    int v_st2 = static_vm_ptr(n, a, 0);
    return v_va + v_cl + v_st1 + v_st2;
}

int main(void) {
    int mat[2][3] = {{1, 2, 3}, {4, 5, 6}};
    printf("typedef %ld\n", test_typedef_loop());
    printf("compat %ld\n", test_compat_and_cond(4));
    printf("structs %ld\n", test_structs(5));
    printf("goto %ld\n", test_nested_goto());
    printf("longjmp %ld\n", test_longjmp_and_rec(6));
    printf("rec %ld\n", rec_2d(4, 7));
    printf("params %d %d\n", f_qual_params(2, 3, mat), f_qual_params_alt(3, mat[1]));
    printf("vm_ext %d\n", test_va_cl_static());
    return 0;
}
