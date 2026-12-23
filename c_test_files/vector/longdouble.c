// std: gnu17
typedef long double v2ld __attribute__((vector_size(32)));
typedef long double v1ld __attribute__((vector_size(16)));
typedef __int128 v2q __attribute__((vector_size(32)));
typedef __int128 v1q __attribute__((vector_size(16)));
static long double take2(v2ld a) { return a[1]; }
static v2ld give2(long double x) { v2ld r = {x, x + 1}; return r; }
int main(void) {
    if (sizeof(v2ld) != 32 || _Alignof(v2ld) != 16 || sizeof(v1ld) != 16) return 1;
    v2ld a = {1.5L, 2.5L};
    v2ld b = a * 2;
    if (b[0] != 3.0L || b[1] != 5.0L) return 2;
    if (take2(a) != 2.5L) return 3;
    if (give2(10)[0] != 10.0L) return 4;
    v2ld c = -a;
    if (c[1] != -2.5L) return 5;
    v2ld d = a / 0.5L;
    if (d[0] != 3.0L) return 6;
    /* comparisons yield __int128 lanes */
    v2q cmp = a < b;
    if (cmp[0] != -1 || cmp[1] != -1) return 7;
    v2q cmp2 = a == b;
    if (cmp2[0] != 0) return 8;
    v1ld e = {1};
    v1ld f = {2};
    v1q cmp3 = e < f;
    if (cmp3[0] != -1) return 9;
    /* the cmp result also converts back to the long double vector */
    v2ld back = a < b;
    v2q bits = (v2q)back;
    if (bits[0] != -1 || bits[1] != -1) return 10;
    a[1] = 7.5L;
    if (a[1] != 7.5L) return 11;
    return 0;
}
