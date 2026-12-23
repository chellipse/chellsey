// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { int x = f(); return x; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { return f(); }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { return f() + 1; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { if (f()) return 1; return 0; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { return 1 && f(); }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { return !f(); }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int g(int a) { return a; }
int main(void) { return g(f()); }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { return (int)f(); }
// ---
// error: type mismatch in conditional expression (`void` vs `int`)
void f(void) {}
int main(void) { int x = 1; return x ? f() : 1; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { int x = (f(), f()); return x; }
// ---
// error: `return` with a value in a function returning `void`
void g(void) { return 1; }
int main(void) { return 0; }
// ---
// error: `return;` with no value in a function returning `int`
int g(void) { return; }
int main(void) { return 0; }
// ---
// error: variable `v` declared `void`
int main(void) { void v; return 0; }
// ---
// error: parameter has `void` type
int f(void x);
int main(void) { return 0; }
// ---
// error: invalid use of void expression
int main(void) { int x; void *v = &x; *v = 1; return 0; }
// ---
// error: void value not ignored as it ought to be
int main(void) { int x; void *v = &x; return *v; }
// ---
// error: invalid use of void expression
int main(void) { int x; void *v = &x; (*v)++; return 0; }
// ---
// error: invalid use of void expression
int main(void) { int x; void *v = &x; *v += 1; return 0; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { switch (f()) { default: return 0; } }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { while (f()) {} return 0; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { int a[f()]; return 0; }
// ---
// error: lvalue required as unary `&` operand
void f(void) {}
int main(void) { int *p = &f(); return 0; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { int x = 0; x = f(); return x; }
// ---
// error: void value not ignored as it ought to be
void f(void) {}
int main(void) { int x = 0; x += f(); return x; }
// ---
// error: case label is not an integer constant expression
void f(void) {}
int main(void) { switch (0) { case (f(), 0): return 0; } return 0; }
// ---
// error: void value not ignored as it ought to be
extern void v;
int main(void) { int x = v; return x; }
// ---
// error: void value not ignored as it ought to be
extern void v;
int main(void) { return v == 0; }
