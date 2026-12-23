// std: gnu17
// A GNU vector comparison result converts (bitwise) to any vector
// type of the same byte size on assignment/initialization/argument/
// return, and the property propagates through operators gcc allows
// (but not through casts, calls or variables — see errors/vector_cmp.c).

typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
typedef short v8s __attribute__((vector_size(16)));
typedef long v2l __attribute__((vector_size(16)));
typedef unsigned char v16uc __attribute__((vector_size(16)));
typedef signed char v16sc __attribute__((vector_size(16)));
typedef int v8i __attribute__((vector_size(32)));
typedef unsigned int v8u __attribute__((vector_size(32)));

static int takeu(v4u m) { return (int)m[0]; }
static v4u give_cmp(v4i a, v4i b) { return a < b; }
static v4u give_u(int x) { return (v4u){x, 0, 0, 0}; }

struct S { v4u m; };

int main(void) {
    v4i a = {1, 2, 3, 4};
    v4i b = {2, 2, 2, 2};
    /* a < b == {-1, 0, 0, 0} */
    v4u m = a < b;
    if (m[0] != 0xffffffffu || m[1] != 0 || m[2] != 0) return 1;
    v4u m2;
    m2 = a < b;
    if (m2[3] != 0) return 2;
    if (takeu(a < b) != -1) return 3;
    if (give_cmp(a, b)[0] != 0xffffffffu) return 4;
    v4i ms = (v4u){1, 2, 3, 4} < 3u;
    if (ms[0] != -1 || ms[1] != -1 || ms[2] != 0) return 5;

    /* same byte size, different element count/type */
    v8s s = a < b;
    if (s[0] != -1 || s[1] != -1 || s[2] != 0 || s[3] != 0 || s[4] != 0) return 6;
    v2d d = a < b;
    v4i dbits = (v4i)d;
    if (dbits[0] != -1 || dbits[2] != 0) return 7;
    v2l l = a < b;
    if (l[0] != 4294967295L || l[1] != 0) return 8;

    /* signed char comparison to unsigned char variable and back */
    v16sc sc = {1, 2, 3};
    v16uc uc = sc < 2;
    if (uc[0] != 255 || uc[1] != 0 || uc[2] != 0) return 10;
    v16uc uc2 = {1, 2, 3};
    v16sc sc2 = uc2 < 2;
    if (sc2[0] != -1 || sc2[2] != 0) return 11;

    /* float comparison result into a float variable (bitwise) */
    v4f f = {1, 2, 3, 4};
    v4f mf = f < (v4f){2, 2, 2, 2};
    if (((v4i)mf)[0] != -1 || ((v4i)mf)[2] != 0) return 12;

    /* 32-byte comparison to unsigned 32-byte vector */
    v8i big = {1, 2, 3, 4, 5, 6, 7, 8};
    v8u bigu = big < 3;
    if (bigu[0] != 0xffffffffu || bigu[2] != 0) return 13;

    /* propagation through operators (left operand carries it) */
    v4u p = (a < b) + give_u(10);
    if (p[0] != 9 || p[1] != 0) return 15;
    v4i q = (a < b) + give_u(10);
    if (q[0] != 9) return 15;
    v4u r = (a < b) + (v4i){1, 1, 1, 1};
    if (r[0] != 0 || r[2] != 1) return 16;
    v4u t = 2 * (a < b);
    if (t[0] != 0xfffffffeu || t[2] != 0) return 17;
    v4u sh = (a < b) << 2;
    if (sh[0] != 0xfffffffcu || sh[1] != 0) return 18;
    v4u ng = -(a < b);
    if (ng[0] != 1 || ng[2] != 0) return 19;
    v4u nt = ~(a < b);
    if (nt[0] != 0 || nt[2] != 0xffffffffu) return 20;
    v4u pl = +(a < b);
    if (pl[0] != 0xffffffffu) return 21;
    v4u bt = (a < b) & (v4i){0xffff, 0xffff, 0xffff, 0xffff};
    if (bt[0] != 0xffff || bt[2] != 0) return 22;
    v4u cf = (a < b) == (v4i){-1, 0, 0, 0};
    if (cf[0] != 0xffffffffu || cf[2] != 0xffffffffu) return 23;

    /* compound assignment from a comparison */
    v4u ca = {5, 5, 5, 5};
    ca += a < b;
    if (ca[0] != 4 || ca[2] != 5) return 24;
    ca &= a == b;
    if (ca[0] != 0 || ca[2] != 0) return 25;

    /* shuffle of a comparison, comma, ternary of comparisons */
    v4u sf = __builtin_shuffle(a < b, (v4i){3, 2, 1, 0});
    if (sf[0] != 0 || sf[3] != 0xffffffffu) return 26;
    v4u cm = (a[0], a < b);
    if (cm[0] != 0xffffffffu) return 27;
    v4u tn = (a[0] < b[0]) ? (a < b) : (a >= b);
    if (tn[0] != 0xffffffffu || tn[2] != 0) return 28;

    /* struct member and array element initialization */
    struct S st = {a < b};
    if (st.m[0] != 0xffffffffu) return 29;
    v4u arr[1] = {a < b};
    if (arr[0][0] != 0xffffffffu) return 30;
    return 0;
}
