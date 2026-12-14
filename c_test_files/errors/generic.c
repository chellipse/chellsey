// error: duplicate compatible type
int main(void) { return _Generic(1, int: 0, int: 1); }
// ---
// error: duplicate compatible type
typedef int I;
int main(void) { return _Generic(1, int: 0, I: 1); }
// ---
// error: duplicate `default` generic association
int main(void) { return _Generic(1, default: 0, default: 1); }
// ---
// error: not compatible with any `_Generic` association
int main(void) { return _Generic(1, double: 0, long: 1); }
// ---
// error: not compatible with any `_Generic` association
int main(void) { const int x = 0; return _Generic(x, const int: 0); }
// ---
// error: not compatible with any `_Generic` association
int main(void) { return _Generic(const int, int: 0); }
// ---
// error: duplicate compatible type
int main(void) { return _Generic(int[3], int[]: 0, int[3]: 1); }
// ---
// error: compatible with more than one `_Generic` association
int main(void) { return _Generic(int[], int[3]: 0, int[4]: 1); }
// ---
// error: use of undeclared identifier
int main(void) { return _Generic(1, int: 0, double: missing); }
// ---
// error: invalid operands to binary `+`
int main(void) { int *p = 0; return _Generic(1, int: 0, double: p + p); }
// ---
// error: cannot decay a `register` array to a pointer
int main(void) { register int a[3]; return _Generic(a, int *: 0, default: 1); }
// ---
// error: left operand of `=` is not assignable
int main(void) { int x = 0; _Generic(x, int: 1, long: x) = 2; return x; }
