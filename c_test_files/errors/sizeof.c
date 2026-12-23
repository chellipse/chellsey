// error: incomplete type `int[]`
/* `sizeof` and `alignof` reject incomplete arrays and functions
   (N3220 6.5.4.5p1). GNU allows `sizeof(void)` and `_Alignof(void)` as 1. */
int main(void) { return sizeof(int[]); }
// ---
// error: incomplete type `int[]`
int main(void) {
    int (*p)[] = 0;
    return sizeof(*p);
}
// ---
// error: undeclared identifier
int main(void) { return sizeof(missing); }
// ---
// error: not assignable
int main(void) {
    int a[3];
    return sizeof(a++);
}
// ---
// error: modifiable lvalue
int main(void) { return sizeof(1++); }
// ---
// error: expected ';'
int main(void) { return sizeof(int) 0; }
// ---
// error: incomplete type `int[]`
int main(void) { return alignof(int[]); }
// ---
// error: expected '('
int main(void) { return alignof int; }
// ---
// error: size of array is negative
int main(void) { return sizeof(int[-1]); }
