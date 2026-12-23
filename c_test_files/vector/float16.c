// std: gnu17
typedef _Float16 v8h __attribute__((vector_size(16)));
typedef _Float16 v16h __attribute__((vector_size(32)));
typedef short v8s __attribute__((vector_size(16)));
typedef float v8f __attribute__((vector_size(32)));
static double take(v8h a) { return (double)a[1] + (double)a[7]; }
static v8h give(double x) { v8h r = {(_Float16)x, (_Float16)(x+1), (_Float16)(x+2), (_Float16)(x+3), (_Float16)(x+4), (_Float16)(x+5), (_Float16)(x+6), (_Float16)(x+7)}; return r; }
int main(void) {
    if (sizeof(v8h) != 16 || _Alignof(v8h) != 16 || sizeof(v16h) != 32) return 1;
    v8h a = {1, 2, 3, 4, 5, 6, 7, 8};
    v8h b = a * 2;
    if (b[0] != 2.0f16 || b[7] != 16.0f16) return 2;
    v8h c = a + b;
    if (c[3] != 12.0f16) return 3;
    v8h d = a / 3;
    _Float16 third = 1.0f16 / 3.0f16;
    if (d[0] != third || d[2] != 1.0f16) return 4;
    if (take(a) != 10.0) return 5;
    v8h g = give(10);
    if (g[0] != 10.0f16 || g[7] != 17.0f16) return 6;
    /* comparisons yield signed short lanes */
    v8s cmp = a < b;
    if (cmp[0] != -1 || cmp[3] != -1) return 7;
    if ((a == a)[2] != -1 || (a != a)[2] != 0) return 8;
    v8h e = -a;
    if (e[1] != -2.0f16) return 9;
    e = a * 0.5f16;
    if (e[1] != 1.0f16) return 10;
    /* convertvector to and from _Float16 */
    v8f fv = __builtin_convertvector(a, v8f);
    if (fv[4] != 5.0f) return 11;
    v8h hv = __builtin_convertvector(fv, v8h);
    if (hv[5] != 6.0f16) return 12;
    /* subscript store and whole-vector copy */
    a[2] = 30;
    if (a[2] != 30.0f16) return 13;
    v16h big = {0};
    big[9] = 3;
    if (big[9] != 3.0f16 || big[0] != 0.0f16) return 14;
    return 0;
}
