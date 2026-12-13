// error: assignable
/* Unary `+` requires an arithmetic operand and yields a non-lvalue (N3220
   6.5.3.3p1, 6.5.16p2, 6.5.3.2p1). parse_unary drops `+`, so chellsey accepts
   assignment, `&`, pointer operands, and `void` operands. */
int main(void) {
    int x = 1;
    +x = 2;
    return x;
}
// ---
// error: lvalue
int main(void) {
    int x = 1;
    int *p = &+x;
    return *p;
}
// ---
// error: arithmetic
int main(void) {
    int x = 1;
    int *p = &x;
    return (+p) != 0;
}
// ---
// error: void
void f(void) {}
int main(void) {
    +f();
    return 0;
}
