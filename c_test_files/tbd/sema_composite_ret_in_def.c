// error: incompatible
/* A function's composite return type across redeclarations governs `return` in
   its body (N3220 6.2.7p4, 6.8.6.4p3, 6.5.16.1p1). chellsey checks `return &a`
   against the definition's `int (*)[]` instead of the composite `int (*)[3]`. */
int (*f(void))[3];
int (*f(void))[] {
    int a[4];
    return &a;
}
int main(void) { return 0; }
