// std: gnu17
// __builtin_shufflevector(v1, v2, idx...): gcc's clang-style shuffle
// with per-argument constant indices; result lane count follows the
// number of index arguments.
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
typedef int v2i __attribute__((vector_size(8)));
typedef int v8i __attribute__((vector_size(32)));
int main(void) {
    v4i a = {1, 2, 3, 4};
    v4i b = {5, 6, 7, 8};
    v4i r = __builtin_shufflevector(a, b, 7, 6, 5, 4);
    if (r[0] != 8 || r[1] != 7 || r[2] != 6 || r[3] != 5) return 1;
    v4i s = __builtin_shufflevector(a, b, 0, 0, 3, 3);
    if (s[0] != 1 || s[1] != 1 || s[2] != 4 || s[3] != 4) return 2;
    v2i t = __builtin_shufflevector(a, b, 7, 0);
    if (t[0] != 8 || t[1] != 1) return 3;
    if (sizeof(t) != 8) return 4;
    v8i big = __builtin_shufflevector(a, b, 0, 1, 2, 3, 4, 5, 6, 7);
    if (big[5] != 6 || big[7] != 8 || sizeof(big) != 32) return 5;
    v4i u = __builtin_shufflevector(a, b, 1 + 1, (2), 3 - 1, 0);
    if (u[0] != 3 || u[1] != 3 || u[2] != 3 || u[3] != 1) return 6;
    v4f f = {1, 2, 3, 4};
    v4f g = {5, 6, 7, 8};
    v4f fr = __builtin_shufflevector(f, g, 4, 5, 6, 7);
    if (fr[0] != 5.0f || fr[3] != 8.0f) return 7;
    v2i w = {9, 10};
    v4i mixed = __builtin_shufflevector(a, w, 5, 4, 0, 3);
    if (mixed[0] != 10 || mixed[1] != 9) return 8;
    if (__builtin_shufflevector(a, b, 2, 2, 2, 2)[0] != 3) return 9;
    v2d dv = {1.5, 2.5};
    v2d dr = __builtin_shufflevector(dv, dv, 1, 0);
    if (dr[0] != 2.5 || dr[1] != 1.5) return 12;
    return 0;
}
