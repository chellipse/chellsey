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
