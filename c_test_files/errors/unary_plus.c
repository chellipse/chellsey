// error: assignable
/* Unary `+` requires an arithmetic operand and yields a non-lvalue
   (N3220 6.5.4.3, 6.5.17p2, 6.5.4.2p1). */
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
// error: modifiable lvalue
int main(void) {
    int x = 1;
    (+x)++;
    return x;
}
// ---
// error: assignable
int main(void) {
    int x = 1;
    (+x) += 1;
    return x;
}
// ---
// error: arithmetic
int main(void) {
    int x = 1;
    int *p = &x;
    return (+p) != 0;
}
// ---
// error: arithmetic
int main(void) {
    int a[3];
    return (+a) != 0;
}
// ---
// error: void
void f(void) {}
int main(void) {
    +f();
    return 0;
}
