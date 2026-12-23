// error: assignment of read-only lvalue of type `const int`
int main(void) { const int x = 1; x = 2; return x; }
// ---
// error: assignment of read-only lvalue of type `const int`
int main(void) { const int x = 1; x += 2; return x; }
// ---
// error: assignment of read-only lvalue of type `const int`
int main(void) { const int x = 1; x++; return x; }
// ---
// error: assignment of read-only lvalue of type `const int`
int main(void) { int x = 1; const int *p = &x; *p = 2; return x; }
// ---
// error: assignment of read-only lvalue of type `const int`
int main(void) { const int a[3]; a[0] = 1; return a[0]; }
// ---
// error: assignment of read-only lvalue of type `int *const`
int main(void) { int x = 1; int *const p = &x; p = 0; return x; }
// ---
// error: incompatible types assigning `int **` to `const int **`
int main(void) { int x = 1; int *p = &x; int **pp = &p; const int **qq = pp; return **qq; }
// ---
// error: conflicting declaration of `f`
void f(int *);
void f(const int *p) { }
int main(void) { return 0; }
// ---
// error: assignment of read-only lvalue of type `const int`
int f(const int x) { x = 2; return x; }
int main(void) { return f(1); }
// ---
// error: invalid use of `restrict`
int main(void) { restrict int x = 1; return x; }
// ---
// error: invalid use of `restrict`
int f(int restrict p) { return p; }
int main(void) { return f(1); }
// ---
// error: type mismatch in conditional expression
int main(void) { int x = 1; int *p = &x; const int *cp = &x; int **a = &p; const int **b = &cp; return (1 ? a : b) == 0; }
