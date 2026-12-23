// std: gnu17
// GNU vector types: sizes/alignments, braced and partial initializers
// (automatic and static), subscript loads/stores, whole-vector copies,
// `_Generic` distinction from arrays and scalars.

typedef int v4i __attribute__((vector_size(16)));
typedef unsigned char v16u __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));
typedef short v8s __attribute__((vector_size(16)));
typedef int v2i __attribute__((vector_size(8)));
typedef int v8i __attribute__((vector_size(32)));

v4i glob = {9, 8, 7, 6};
static v4i sglob = {1, 2};

int main(void) {
    if (sizeof(v4i) != 16 || _Alignof(v4i) != 16) return 1;
    if (sizeof(v16u) != 16 || sizeof(v2d) != 16) return 2;
    if (sizeof(v4f) != 16 || sizeof(v8s) != 16) return 3;
    if (sizeof(v2i) != 8 || _Alignof(v2i) != 8) return 4;
    if (sizeof(v8i) != 32 || _Alignof(v8i) != 16) return 5;

    v4i a = {1, 2, 3, 4};
    if (a[0] != 1 || a[3] != 4) return 6;
    a[1] = 42;
    if (a[1] != 42) return 7;
    a[2] += 10;
    if (a[2] != 13) return 8;

    v4i p = {7};
    if (p[0] != 7 || p[1] != 0 || p[3] != 0) return 9;
    v4i z = {};
    if (z[0] != 0 || z[3] != 0) return 10;
    v4i b = a;
    if (b[1] != 42 || b[3] != 4) return 11;
    b = glob;
    if (b[2] != 7) return 12;
    if (sglob[0] != 1 || sglob[1] != 2 || sglob[2] != 0) return 13;

    v2d d = {1.5, 2.5};
    if (d[0] != 1.5 || d[1] != 2.5) return 14;
    v16u u = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16};
    if (u[15] != 16) return 15;

    if (_Generic(a, v4i: 1, int *: 2, default: 0) != 1) return 16;
    if (_Generic(a, int: 1, default: 0) != 0) return 17;
    if (_Generic((v4i){1, 2, 3, 4}, v4i: 1, default: 0) != 1) return 18;
    return 0;
}
