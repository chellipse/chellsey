// error: `static` may not be used without an array size
int f(int a[static]) { return a[0]; }
int main(void) { int a[3]; return f(a); }
// ---
// error: assignment of read-only lvalue of type `int *const`
int f(int a[const]) { a = 0; return 0; }
int main(void) { int a[3]; return f(a); }
// ---
// error: assignment of read-only lvalue of type `int *const`
int f(int a[static const 3]) { a = 0; return 0; }
int main(void) { int a[3]; return f(a); }
// ---
// error: `static` or type qualifiers in array declarator are not allowed here
int a[static 3];
int main(void) { return a[0]; }
// ---
// error: `static` or type qualifiers in array declarator are not allowed here
int main(void) { int a[const 3]; return a[0]; }
// ---
// error: `static` or type qualifiers in array declarator are not allowed here
struct S { int a[static 3]; };
int main(void) { struct S s; return s.a[0]; }
// ---
// error: `static` or type qualifiers in array declarator are not allowed here
int main(void) { return (int)sizeof(int[static 3]); }
// ---
// error: `static` or type qualifiers in array declarator are not allowed here
int f(int a[3][static 2]) { return a[0][0]; }
int main(void) { int a[3][2] = {{8}}; return f(a); }
// ---
// error: `static` or type qualifiers in array declarator are not allowed here
int f(int (*a)[static 3]) { return (*a)[0]; }
int main(void) { int a[3]; return f(&a); }
// ---
// error: `static` or type qualifiers in array declarator are not allowed here
typedef int T[static 3];
int main(void) { T a; return a[0]; }
