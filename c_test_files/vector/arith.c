// std: gnu17
// GNU vector arithmetic/comparison across element types and sizes,
// scalar broadcasts on either side, shifts by scalar and vector,
// casts, __builtin_shuffle/__builtin_convertvector shapes. Every
// result is checked elementwise; values stay clear of UB (no signed
// overflow, no divide-by-zero, shift counts below the element width).

typedef signed char v16sc __attribute__((vector_size(16)));
typedef unsigned char v16uc __attribute__((vector_size(16)));
typedef short v8s __attribute__((vector_size(16)));
typedef unsigned short v8us __attribute__((vector_size(16)));
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
typedef long v2l __attribute__((vector_size(16)));
typedef int v2i __attribute__((vector_size(8)));
typedef long long v2ll __attribute__((vector_size(16)));
typedef int v8i __attribute__((vector_size(32)));
typedef float v4f __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
typedef float v8f __attribute__((vector_size(32)));
typedef double v4d __attribute__((vector_size(32)));

int main(void) {
    /* signed char: promotions must not widen the result type */
    v16sc sc = {1, -2, 3, -4, 5, -6, 7, -8, 9, -10, 11, -12, 13, -14, 15, -16};
    v16sc scb = sc * 2;
    if (scb[0] != 2 || scb[1] != -4 || scb[15] != -32) return 1;
    scb = sc + sc;
    if (scb[3] != -8 || scb[14] != 30) return 2;
    if ((sc < 0)[1] != -1 || (sc < 0)[2] != 0) return 3;
    if (sizeof(sc + sc) != 16) return 4;

    /* unsigned char wraparound is defined */
    v16uc uc = {200, 100, 50, 0, 255, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11};
    v16uc ucb = uc + 100;
    if (ucb[0] != 44 || ucb[1] != 200 || ucb[4] != 99) return 5;
    ucb = uc >> 2;
    if (ucb[0] != 50 || ucb[4] != 63) return 6;
    if ((uc == 200)[0] != -1 || (uc == 200)[1] != 0) return 7;

    /* short, both signs */
    v8s s = {-1000, 2000, -3000, 4000, -5000, 6000, -7000, 8000};
    v8s sb = s / 2;
    if (sb[0] != -500 || sb[3] != 2000 || sb[7] != 4000) return 8;
    sb = -s;
    if (sb[0] != 1000 || sb[5] != -6000) return 9;
    sb = s % 3000;
    if (sb[1] != 2000 || sb[2] != 0 || sb[3] != 1000) return 10;
    v8us us = (v8us)s;
    if (us[0] != 64536 || us[1] != 2000) return 11;

    /* int: every binary operator, scalar on either side */
    v4i a = {3, -5, 7, 11};
    v4i b = {4, 2, -3, 5};
    v4i r;
    r = a + b;  if (r[0] != 7 || r[1] != -3 || r[2] != 4 || r[3] != 16) return 12;
    r = a - b;  if (r[0] != -1 || r[1] != -7 || r[2] != 10) return 13;
    r = a * b;  if (r[0] != 12 || r[1] != -10 || r[2] != -21 || r[3] != 55) return 14;
    r = a / b;  if (r[0] != 0 || r[1] != -2 || r[2] != -2 || r[3] != 2) return 15;
    r = (v4i){20, -21, 22, -23} % (v4i){6, 4, -5, 3};
    if (r[0] != 2 || r[1] != -1 || r[2] != 2 || r[3] != -2) return 16;
    r = a & b;  if (r[0] != 0 || r[1] != 2 || r[3] != 1) return 17;
    r = a | b;  if (r[0] != 7 || r[1] != -5) return 18;
    r = a ^ b;  if (r[0] != 7 || r[1] != -7) return 19;
    r = 10 + a; if (r[1] != 5) return 20;
    r = 10 - a; if (r[0] != 7 || r[1] != 15) return 21;
    r = 2 * a;  if (r[2] != 14) return 22;
    r = 100 / (v4i){4, 5, 10, 25}; if (r[0] != 25 || r[3] != 4) return 23;
    r = a << 3; if (r[0] != 24 || r[1] != -40) return 24;
    r = a >> 2; if (r[0] != 0 || r[1] != -2 || r[2] != 1) return 25;
    r = a << (v4i){1, 2, 3, 4}; if (r[0] != 6 || r[1] != -20 || r[2] != 56 || r[3] != 176) return 26;
    r = (v4i){-64, 64, -1, 100} >> (v4i){2, 3, 1, 2};
    if (r[0] != -16 || r[1] != 8 || r[2] != -1 || r[3] != 25) return 27;
    r = -a; if (r[0] != -3 || r[3] != -11) return 28;
    r = ~a; if (r[0] != -4 || r[1] != 4) return 29;
    r = +a; if (r[2] != 7) return 30;

    /* comparisons: every relational operator, all-elements masks */
    r = a < b;  if (r[0] != -1 || r[1] != -1 || r[2] != 0 || r[3] != 0) return 31;
    r = a <= b; if (r[0] != -1 || r[1] != -1 || r[2] != 0) return 32;
    r = a > b;  if (r[0] != 0 || r[1] != 0 || r[2] != -1 || r[3] != -1) return 33;
    r = a >= b; if (r[2] != -1 || r[3] != -1 || r[0] != 0) return 34;
    r = a == b; if (r[0] != 0 || r[3] != 0) return 35;
    r = a != b; if (r[0] != -1 || r[1] != -1 || r[2] != -1 || r[3] != -1) return 36;
    r = a == a; if (r[0] != -1 || r[3] != -1) return 37;
    r = a < 4;  if (r[0] != -1 || r[1] != -1 || r[2] != 0) return 38;
    r = 4 < a;  if (r[0] != 0 || r[2] != -1) return 39;
    r = a >= 7; if (r[2] != -1 || r[3] != -1 || r[0] != 0) return 40;
    if (sizeof(a < b) != 16) return 41;

    /* unsigned comparisons are unsigned */
    v4u ua = {1u, 4000000000u, 3u, 0u};
    v4i ur = ua < 2u;
    if (ur[0] != -1 || ur[1] != 0 || ur[3] != -1) return 42;
    v4u uru = ua >> 30;
    if (uru[1] != 3 || uru[0] != 0) return 43;

    /* long / long long elements */
    v2l l = {10000000000L, -20000000000L};
    v2l lr = l * 3;
    if (lr[0] != 30000000000L || lr[1] != -60000000000L) return 44;
    lr = l >> 4;
    if (lr[0] != 625000000L || lr[1] != -1250000000L) return 45;
    v2ll ll = {5, -5};
    if ((ll > 0)[0] != -1LL || (ll > 0)[1] != 0) return 46;

    /* 8-byte and 32-byte vectors */
    v2i w = {40, 2};
    v2i wr = w / w;
    if (wr[0] != 1 || wr[1] != 1) return 47;
    wr = w << 1;
    if (wr[0] != 80 || wr[1] != 4) return 48;
    v8i big = {1, 2, 3, 4, 5, 6, 7, 8};
    v8i bigr = big * big;
    if (bigr[0] != 1 || bigr[5] != 36 || bigr[7] != 64) return 49;
    bigr = big << 2;
    if (bigr[7] != 32) return 50;
    if ((big > 4)[4] != -1 || (big > 4)[3] != 0) return 51;
    bigr = -big;
    if (bigr[2] != -3) return 52;

    /* floats: arithmetic, broadcasts of int scalars, comparisons */
    v4f f = {1.5f, -2.5f, 3.0f, 0.5f};
    v4f fr = f + f;
    if (fr[0] != 3.0f || fr[1] != -5.0f) return 53;
    fr = f * 4;
    if (fr[1] != -10.0f || fr[3] != 2.0f) return 54;
    fr = 2.0f * f;
    if (fr[2] != 6.0f) return 55;
    fr = -f;
    if (fr[1] != 2.5f) return 56;
    fr = f / (v4f){0.5f, 0.5f, 2.0f, 0.25f};
    if (fr[0] != 3.0f || fr[2] != 1.5f || fr[3] != 2.0f) return 57;
    if ((f < 1.0f)[0] != 0.0f || (f < 1.0f)[1] != -1.0f) return 58;
    if ((f == (v4f){1.5f, 0, 3.0f, 0})[2] != -1.0f) return 59;
    if ((f != f)[0] != 0.0f) return 60;

    v2d d = {10.0, -4.0};
    v2d dr = d / 2.0;
    if (dr[0] != 5.0 || dr[1] != -2.0) return 61;
    dr = d * (v2d){2.0, 0.5};
    if (dr[0] != 20.0 || dr[1] != -2.0) return 62;
    if ((d > 0.0)[0] != -1.0 || (d > 0.0)[1] != 0.0) return 63;

    v8f f8 = {1, 2, 3, 4, 5, 6, 7, 8};
    v8f f8r = f8 + 1.0f;
    if (f8r[7] != 9.0f || f8r[0] != 2.0f) return 64;
    v4d d4 = {1.0, 2.0, 4.0, 8.0};
    v4d d4r = d4 * 2;
    if (d4r[3] != 16.0 || d4r[1] != 4.0) return 65;

    /* compound assignment and increments on whole vectors */
    v4i c = {1, 2, 3, 4};
    c += 10;   if (c[0] != 11 || c[3] != 14) return 66;
    c -= c;    if (c[1] != 0) return 67;
    c = (v4i){8, 9, 10, 11};
    c *= 2;    if (c[2] != 20) return 68;
    c /= 2;    if (c[0] != 8 || c[3] != 11) return 69;
    c %= 4;    if (c[0] != 0 || c[1] != 1 || c[2] != 2 || c[3] != 3) return 70;
    c <<= 2;   if (c[1] != 4) return 71;
    c >>= 1;   if (c[3] != 6) return 72;
    c &= 3;    if (c[3] != 2) return 73;
    c |= 8;    if (c[3] != 10) return 74;
    c ^= 15;   if (c[0] != 7 || c[3] != 5) return 75;
    v4i pre = ++c;
    if (pre[0] != 8 || c[3] != 6) return 76;
    v4i post = c++;
    if (post[0] != 8 || c[0] != 9 || post[3] != 6 || c[3] != 7) return 77;
    --c;
    if (c[0] != 8) return 78;

    /* rvalue subscripts and variable indexes */
    int idx = 2;
    if ((a + b)[idx] != 4) return 79;
    if ((a * 2)[1] != -10) return 80;
    v4i arr = {5, 6, 7, 8};
    arr[idx + 1] += 100;
    if (arr[3] != 108) return 81;

    /* casts between same-size vectors reinterpret; scalar casts of
       matching size reinterpret the bit pattern */
    v4u bits = (v4u)(v4i){-1, 0, 1, -2147483647 - 1};
    if (bits[0] != 4294967295u || bits[3] != 2147483648u) return 82;
    v4i back = (v4i)bits;
    if (back[0] != -1 || back[3] != -2147483647 - 1) return 83;
    unsigned long long u16lo = (unsigned long long)(v2i){7, 9};
    if (u16lo != 0x900000007ULL) return 84;

    /* __builtin_convertvector: elementwise conversion, count may change */
    v4f cf = __builtin_convertvector((v4i){1, -2, 3, -4}, v4f);
    if (cf[0] != 1.0f || cf[1] != -2.0f || cf[3] != -4.0f) return 85;
    v4i ci = __builtin_convertvector((v4f){1.9f, -1.9f, 3.5f, -3.5f}, v4i);
    if (ci[0] != 1 || ci[1] != -1 || ci[2] != 3 || ci[3] != -3) return 86;
    v8i cs = __builtin_convertvector((v8s){100, -200, 300, -400, 500, -600, 700, -800}, v8i);
    if (cs[1] != -200 || cs[7] != -800 || sizeof(cs) != 32) return 87;
    v2d cd = __builtin_convertvector((v2l){15, -25}, v2d);
    if (cd[0] != 15.0 || cd[1] != -25.0) return 88;

    /* __builtin_shuffle: two- and three-argument forms, mask types */
    v4i sh = {10, 20, 30, 40};
    v4i shr = __builtin_shuffle(sh, (v4i){1, 1, 3, 0});
    if (shr[0] != 20 || shr[1] != 20 || shr[2] != 40 || shr[3] != 10) return 89;
    shr = __builtin_shuffle(sh, (v4i){-5, 6, 7, 8}, (v4i){0, 4, 5, 6});
    if (shr[0] != 10 || shr[1] != -5 || shr[2] != 6 || shr[3] != 7) return 90;
    v4i shmask = __builtin_shuffle(sh, sh, (v4u){4, 6, 0, 1});
    if (shmask[0] != 10 || shmask[1] != 30) return 91;
    v4f shf = __builtin_shuffle(f, f, (v4i){3, 2, 1, 0});
    if (shf[0] != 0.5f || shf[3] != 1.5f) return 92;

    /* _Float32/_Float64 elements behave like float/double lanes */
    {
        typedef _Float32 v4f32 __attribute__((vector_size(16)));
        typedef _Float64 v2f64 __attribute__((vector_size(16)));
        v4f32 x = {1.5f32, 2.5f32, 3.5f32, 4.5f32};
        v4f32 y = x * 2;
        if (y[0] != 3.0f32 || y[3] != 9.0f32) return 95;
        if ((x < y)[0] != -1.0f32 || (x < y)[3] != -1.0f32) return 96;
        v2f64 d0 = {1.5, 2.5};
        v2f64 d1 = d0 + 1;
        if (d1[0] != 2.5 || d1[1] != 3.5) return 97;
        if (sizeof(x) != 16 || sizeof(d0) != 16) return 98;
    }

    /* ternary choosing between vectors */
    v4i sel = (a[0] < 10) ? a : b;
    if (sel[2] != 7) return 93;
    sel = (a[0] > 10) ? a : b;
    if (sel[2] != -3) return 94;
    return 0;
}
