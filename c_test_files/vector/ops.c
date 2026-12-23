// std: gnu17
// GNU vector operators: elementwise arithmetic/bitwise/shifts with
// scalar broadcasts, comparisons yielding -1/0 signed masks,
// subscript compound assignment, casts between same-size vectors and
// same-size integers, __builtin_shuffle and __builtin_convertvector.

typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
typedef unsigned char v16u __attribute__((vector_size(16)));
typedef int v2i __attribute__((vector_size(8)));

int main(void) {
    v4i a = {1, 2, 3, 4};
    v4i b = {10, 20, 30, 40};
    v4i c;

    c = a + b;
    if (c[0] != 11 || c[1] != 22 || c[3] != 44) return 1;
    c = a * 3;
    if (c[0] != 3 || c[3] != 12) return 2;
    c = 100 - a;
    if (c[0] != 99 || c[3] != 96) return 3;
    c = 100 / a;
    if (c[0] != 100 || c[3] != 25) return 4;
    c = b % a;
    if (c[1] != 0 || c[2] != 0) return 5;
    c = a << 2;
    if (c[1] != 8 || c[3] != 16) return 6;
    c = b >> 1;
    if (c[0] != 5 || c[3] != 20) return 7;
    c = a << (v4i){1, 2, 3, 4};
    if (c[0] != 2 || c[1] != 8 || c[2] != 24 || c[3] != 64) return 8;
    c = -a;
    if (c[0] != -1 || c[3] != -4) return 9;
    c = ~a;
    if (c[0] != -2 || c[3] != -5) return 10;
    c = a & b;
    if (c[0] != 0 || c[1] != 0 || c[2] != 2 || c[3] != 8) return 11;
    c = a | b;
    if (c[0] != 11 || c[3] != 44) return 12;
    c = a ^ b;
    if (c[0] != 11 || c[3] != 36) return 13;

    if ((a < b)[0] != -1 || (a < b)[3] != -1) return 14;
    if ((a > b)[0] != 0 || (a == b)[0] != 0 || (a >= b)[1] != 0) return 15;
    if ((a < 3)[0] != -1 || (a < 3)[3] != 0) return 16;
    if ((3 < a)[0] != 0 || (3 < a)[3] != -1) return 17;

    v4f f = {1.5f, 2.5f, 3.5f, 4.5f};
    v4f sf = f * 2.0f;
    if (sf[1] != 5.0f || sf[3] != 9.0f) return 18;
    sf = f * 2;
    if (sf[0] != 3.0f || sf[2] != 7.0f) return 19;
    if ((f < (v4f){2, 0, 0, 0})[0] != -1 || (f < (v4f){2, 0, 0, 0})[1] != 0) return 20;

    a[1] += 5;
    a[2] *= 10;
    if (a[1] != 7 || a[2] != 30) return 21;
    a += 100;
    if (a[0] != 101 || a[3] != 104) return 22;
    v4i post = a++;
    if (post[0] != 101 || a[0] != 102) return 23;
    ++a;
    if (a[0] != 103) return 24;

    v4u u = (v4u)a;
    if (u[2] != 131u) return 25;
    v4i back = (v4i)u;
    if (back[2] != a[2]) return 26;
    v2i w = (v2i)(unsigned long long)0x0000000100000002ULL;
    if (w[0] != 2 || w[1] != 1) return 27;
    unsigned long long lu = (unsigned long long)(v2i){5, 6};
    if (lu != 0x600000005ULL) return 28;

    v4i sh1 = __builtin_shuffle(a, (v4i){3, 2, 1, 0});
    if (sh1[0] != a[3] || sh1[3] != a[0]) return 29;
    v4i sh2 = __builtin_shuffle(a, a, (v4i){4, 5, 6, 7});
    if (sh2[0] != a[0] || sh2[3] != a[3]) return 30;
    v4i m = {0, 0, 0, 0};
    v4i sh3 = __builtin_shuffle(a, m);
    if (sh3[0] != a[0] || sh3[2] != a[0]) return 31;

    v4f cv = __builtin_convertvector(a, v4f);
    if (cv[0] != (float)a[0] || cv[3] != (float)a[3]) return 32;
    v4i cv2 = __builtin_convertvector(f, v4i);
    if (cv2[0] != 1 || cv2[2] != 3) return 33;
    v16u cu = __builtin_convertvector((v16u){9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 1, 2, 3, 4, 5, 6}, v16u);
    if (cu[15] != 6) return 34;
    return 0;
}
