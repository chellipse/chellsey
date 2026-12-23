// error: requires three arguments
int f(void) { return __builtin_choose_expr(1, 2); }
// ---
// error: is not an integer constant expression
int f(int x) { return __builtin_choose_expr(x, 1, 2); }
// ---
// error: use of undeclared identifier
int f(void) { return __builtin_choose_expr(1, 2, missing); }
// ---
// error: left operand of `=` is not assignable
void f(int x) { __builtin_choose_expr(0, x, 2) = 3; }
