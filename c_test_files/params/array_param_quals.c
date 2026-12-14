// std: c17
// 6.7.6.3p7: `static` and type qualifiers in the outermost array
// declarator of a parameter apply to the adjusted pointer parameter.
int printf(const char *, ...);

int sum_static(int a[static 3]) { return a[0] + a[1] + a[2]; }
int bump_const(int a[const]) { a[0] += 1; return (int)sizeof(a); }
int bump_restrict(int a[restrict static 3]) { a[2] = 30; return a[0] + a[2]; }
int bump_volatile(int a[volatile 2]) { a[1] = 20; return a[1]; }
int first2d(int a[static 2][2]) { return a[1][1]; }
int plain_decl(int a[const 3]);
int plain_decl(int a[3]) { a = 0; return a == 0; }

typedef int Row[3];
int row_param(Row a[static 2]) { return a[1][2]; }

int apply(int (*g)(int a[static 2]), int *a) { return g(a); }
int second(int a[static 2]) { return a[1]; }

int main(void) {
    int a[3] = {1, 2, 3};
    int b[2][2] = {{0, 0}, {0, 40}};
    int rows[2][3] = {{0, 0, 0}, {0, 0, 50}};
    int r1 = sum_static(a);
    int r2 = bump_const(a);
    int r3 = bump_restrict(a);
    int r4 = bump_volatile(a);
    int r5 = first2d(b);
    int r6 = plain_decl(a);
    int r7 = a[0];
    int r8 = row_param(rows);
    int r9 = apply(second, a);
    printf("%d %d %d %d %d %d %d %d %d\n", r1, r2, r3, r4, r5, r6, r7, r8, r9);
    return sum_static(a) - 52;
}
