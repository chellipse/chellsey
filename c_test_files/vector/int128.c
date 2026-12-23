// std: gnu17
typedef __int128 v1q __attribute__((vector_size(16)));
typedef unsigned __int128 v1uq __attribute__((vector_size(16)));
typedef __int128 v2q __attribute__((vector_size(32)));
typedef unsigned __int128 v2uq __attribute__((vector_size(32)));
static __int128 take1(v1q a) { return a[0]; }
static v1q give1(__int128 x) { v1q r = {x}; return r; }
static long take2(v2q a) { return (long)a[1]; }
static v2q give2(__int128 x, __int128 y) { v2q r = {x, y}; return r; }
int main(void) {
    if (sizeof(v1q) != 16 || sizeof(v2q) != 32 || _Alignof(v1q) != 16) return 1;
    __int128 big = (__int128)1000000000000LL * 1000000000LL;
    v1q a = {big};
    v1q b = a + a;
    if (take1(b) != big * 2) return 2;
    if (take1(give1(big)) != big) return 3;
    v1q c = b / 4;
    if (take1(c) != big / 2) return 4;
    v1q d = b % 1000000007LL;
    if (take1(d) != (big * 2) % 1000000007LL) return 5;
    v1q e = a << 2;
    if (take1(e) != big * 4) return 6;
    v1q f = e >> 33;
    if (take1(f) != big / 2147483648LL) return 7;
    if ((a < b)[0] != -1) return 8;
    if ((a == b)[0] != 0) return 9;
    v1uq u = (v1uq)b;
    if (u[0] != (unsigned __int128)(big * 2)) return 10;
    v1uq ush = u >> 4;
    if (ush[0] != (unsigned __int128)(big * 2) / 16) return 11;
    v2q g = {1, 2000000000LL};
    if (take2(g) != 2000000000L) return 12;
    v2q h = give2(3, big);
    if (h[1] != big) return 13;
    v2q neg = -g;
    if (neg[0] != -1 || (long)neg[1] != -2000000000L) return 14;
    v2uq un = (v2uq)g;
    if (un[1] != 2000000000u) return 15;
    a[0] = 42;
    if (a[0] != 42) return 16;
    /* shift by a vector count */
    v2q sc = g << (v2q){1, 2};
    if (sc[0] != 2 || sc[1] != (__int128)8000000000LL) return 17;
    return 0;
}
