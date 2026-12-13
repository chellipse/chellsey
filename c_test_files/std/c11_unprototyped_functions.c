// std: c11
// Before C23 `()` declares a function without a prototype. Calls passing no
// arguments, `()` definitions, and a later `(void)` prototype are all valid.
int f();
int g() { return 4; }
int f(void) { return 3; }
int main() { return f() + g(); }
