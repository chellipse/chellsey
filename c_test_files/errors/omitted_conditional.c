// error: value used where a scalar is required
// std: gnu17
int f(void) { struct S { int n; } x = {1}; return (x ?: x).n; }
// ---
// error: type mismatch in conditional expression
// std: gnu17
int f(void) { struct S { int n; } x = {1}; return (1 ?: x).n; }
