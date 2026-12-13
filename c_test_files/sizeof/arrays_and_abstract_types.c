/* Arrays and abstract types under `sizeof`/`alignof` (N3220 6.5.4.5):
   declarator precedence (`int*[5]` vs `int(*)[5]`), multi-dimensional
   subscripts, pointer-to-array dereference, and parameter adjustment
   for arrays with an incomplete first dimension. */
int param_incomplete_first(int p[][3]) {
    return sizeof p == 8 && sizeof *p == 12 && sizeof p[0][0] == 4;
}
int param_plain_array(int p[100]) {
    return sizeof p == 8 && sizeof *p == 4;
}

int main(void) {
    /* `*` binds looser than `[]` in abstract declarators. */
    if (sizeof(int *[5]) != 40) return 1;
    if (sizeof(int (*)[5]) != 8) return 2;
    if (sizeof(*(int (*)[5])0) != 20) return 3;
    if (sizeof(int *(*)[5]) != 8) return 4;
    if (sizeof(*(int *(*)[5])0) != 40) return 5;
    if (sizeof(char *[2][3]) != 48) return 6;
    if (sizeof(int[2][3][4]) != 96) return 7;
    if (sizeof(int(*)) != 8) return 8;
    if (alignof(int (*)[5]) != 8) return 9;
    if (alignof(int *[5]) != 8) return 10;

    /* Subscripts of multi-dimensional arrays step down one dimension. */
    int m[2][3][4];
    if (sizeof m != 96) return 11;
    if (sizeof m[0] != 48) return 12;
    if (sizeof *m != 48) return 13;
    if (sizeof **m != 16) return 14;
    if (sizeof m[0][1] != 16) return 15;
    if (sizeof ***m != 4) return 16;
    if (sizeof(m[1]) != 48) return 17;
    if (sizeof(m[1][2][3]) != 4) return 18;

    /* Pointer to an array: dereference recovers the array type. */
    int a[5];
    int (*p)[5] = &a;
    if (sizeof p != 8) return 19;
    if (sizeof *p != 20) return 20;
    if (sizeof p[0] != 20) return 21;
    if (sizeof **p != 4) return 22;
    if (sizeof &a != 8) return 23;
    if (sizeof *&a != 20) return 24;

    /* Array-parameters decay to pointers even when the first bound is
       omitted or the declared bound is anything at all. */
    int mm[2][3];
    if (!param_incomplete_first(mm)) return 25;
    int flat[3];
    if (!param_plain_array(flat)) return 26;
    return 0;
}
