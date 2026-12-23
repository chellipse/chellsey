// std: gnu17
// `vector_size` on a declarator with a pointer/array/function
// derivation names the base type (gcc): `int *p` with the attribute
// is a pointer to a vector, an array of vectors, or a function
// returning a vector — never a vector of pointers.
typedef int v4i __attribute__((vector_size(16)));
typedef int *vA __attribute__((vector_size(16)));
typedef int * __attribute__((vector_size(16))) vC;
typedef int **vB __attribute__((vector_size(16)));
typedef int vArr[2] __attribute__((vector_size(16)));
typedef int retf(void) __attribute__((vector_size(16)));
static int gv[4] = {10, 20, 30, 40};
static vA pa;
static v4i ret_impl(void) { return (v4i){7, 8, 9, 10}; }
static retf *as_retf;
int main(void) {
    if (sizeof(vA) != 8 || sizeof(vC) != 8 || sizeof(vB) != 8) return 1;
    if (sizeof(vArr) != 32) return 2;
    if (_Generic((vA)0, v4i *: 1, int **: 2, default: 0) != 1) return 3;
    vArr arr = {{1, 2, 3, 4}, {5, 6, 7, 8}};
    if (arr[0][2] != 3 || arr[1][0] != 5 || arr[1][3] != 8) return 4;
    vA p = (vA)gv;
    if ((*p)[0] != 10 || (*p)[3] != 40) return 5;
    pa = p;
    if ((*pa)[1] != 20) return 6;
    (*p)[1] = 99;
    if (gv[1] != 99) return 7;
    vC q = (vC)gv;
    if ((*q)[2] != 30) return 8;
    vB pp = (vB)&pa;
    if ((**pp)[0] != 10) return 9;
    retf *fp = (retf *)ret_impl;
    v4i r = fp();
    if (r[0] != 7 || r[3] != 10) return 10;
    (void)as_retf;
    return 0;
}
