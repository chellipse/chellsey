// std: gnu17
typedef _Float128 v2q __attribute__((vector_size(32)));
typedef _Float128 v1q __attribute__((vector_size(16)));
typedef __int128 v2i128 __attribute__((vector_size(32)));
static _Float128 take2(v2q a) { return a[1]; }
static v2q give2(_Float128 x) { v2q r = {x, x + 1}; return r; }
int main(void) {
    if (sizeof(v2q) != 32 || _Alignof(v2q) != 16 || sizeof(v1q) != 16) return 1;
    v2q a = {1.5Q, 2.5Q};
    v2q b = a * 2;
    if (b[0] != 3.0Q || b[1] != 5.0Q) return 2;
    if (take2(a) != 2.5Q) return 3;
    if (give2(10)[0] != 10.0Q) return 4;
    v2q c = -a;
    if (c[1] != -2.5Q) return 5;
    v2q d = a / 0.5Q;
    if (d[0] != 3.0Q) return 6;
    /* comparisons yield __int128 lanes */
    v2i128 cmp = a < b;
    if (cmp[0] != -1 || cmp[1] != -1) return 7;
    if ((a == b)[0] != 0) return 8;
    v1q e = {1.25Q};
    if (e[0] * 4 != 5.0Q) return 9;
    a[1] = 7.5Q;
    if (a[1] != 7.5Q) return 10;
    return 0;
}
