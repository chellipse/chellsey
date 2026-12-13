// error: use of undeclared label `missing`
int main(void) { goto missing; }
// ---
// error: redefinition of label `L`
int main(void) { L: L: return 0; }
// ---
// error: called object `f` is not a function
int f(void) { return 0; }
int main(void) { int f = 1; return f(); }
