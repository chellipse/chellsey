// error: use of undeclared label `missing`
int main(void) { goto missing; }
// ---
// error: redefinition of label `L`
int main(void) { L: L: return 0; }
// ---
// error: duplicate label declaration `a`
int main(void) { __label__ a; __label__ a; goto a; a: return 0; }
// ---
// error: label `a` used but not defined
int main(void) { __label__ a; goto a; return 0; }
// ---
// error: expected an expression
int main(void) { int x = 0; __label__ a; goto a; a: return x; }
// ---
// error: called object `f` is not a function
int f(void) { return 0; }
int main(void) { int f = 1; return f(); }
// ---
// error: label `L` referenced outside of any function
void *p = &&L;
int main(void) { return p != 0; }
// ---
// error: use of undeclared label `missing`
int main(void) { void *p = &&missing; return p != 0; }
// ---
// error: computed goto must be pointer type
int main(void) { goto *1; }
// ---
// error: computed goto must be pointer type
int main(void) { double d = 0.0; goto *d; }
// ---
// error: computed goto must be pointer type
int main(void) { char a[4] = {0}; goto *a; }
// ---
// error: computed goto must be pointer type
void helper(void) {}
int main(void) { goto *helper; }
// ---
// error: computed goto must be pointer type
struct S { int x; };
int main(void) { struct S s = {0}; goto *s; }
// ---
// error: enumerator value for `E` is not an integer constant
int main(void) { enum { E = &&b - &&a }; a: b: return E; }
// ---
// error: duplicate label declaration `a`
#define DUP(x) ({ __label__ a, a; goto a; a: (x); })
int main(void) { return DUP(1); }
// ---
// error: label `a` used but not defined
#define NODEF(x) ({ __label__ a; goto a; (x); })
int main(void) { return NODEF(1); }
// ---
// error: jump into statement expression
int main(void) { __label__ a; goto a; ({ a: 1; }); return 0; }
