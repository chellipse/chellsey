// tbd: arithmetic on `void *` is not yet supported
int main(void) { int x; void *v = &x; v = v + 1; return 0; }
// ---
// tbd: arithmetic on `void *` is not yet supported
int main(void) { int x; void *v = &x; v++; return 0; }
// ---
// tbd: arithmetic on `void *` is not yet supported
int main(void) { int x; void *v = &x; v += 1; return 0; }
// ---
// tbd: arithmetic on `void *` is not yet supported
int main(void) { int x; void *v = &x; return v - v; }
// ---
// tbd: arithmetic on `void *` is not yet supported
int main(void) { int x; void *v = &x; --v; return 0; }
// ---
// tbd: arithmetic on `void *` is not yet supported
int main(void) { int x; void *v = &x; return 1 + v != 0; }
// ---
// error: invalid operands to binary `+` (`void *` and `void *`)
int main(void) { int x; void *v = &x; return (v + v) != 0; }
// ---
// error: incompatible types assigning `long *` to `int *`
int main(void) { int *p = 0; long *q = 0; p = q; return 0; }
// ---
// error: incompatible types assigning `int **` to `void **`
int main(void) { void **pp = 0; int **ip = 0; pp = ip; return 0; }
// ---
// error: comparison of incompatible types `int *` and `void *`
int main(void) { int x; int *p = &x; void *v = p; return p < v; }
// ---
// error: type mismatch in conditional expression (`int *` vs `long *`)
int main(void) { int *p = 0; long *q = 0; return *(1 ? p : q); }
// ---
// error: incompatible types assigning `void *` to `int`
int main(void) { int x = (void *)0; return x; }
// ---
// error: incompatible types assigning `long *` to `int *`
int main(void) { int *p = (long *)0; return 0; }
// ---
// error: case label is not an integer constant expression
int main(void) { switch (0) { case (long)(void *)0: return 1; } return 0; }
// ---
// error: invalid type argument of unary `*` (have `int`)
int main(void) { int x = 0; return *x; }
// ---
// error: lvalue required as unary `&` operand
int main(void) { int x = 0; int *p = &(x + 1); return 0; }
// ---
// error: invalid operands to binary `*` (`int *` and `int`)
int main(void) { int x = 0; int *p = &x; return (p * 2) != 0; }
// ---
// error: comparison of incompatible types `int *` and `int`
int main(void) { int x = 0; int *p = &x; return p == 1; }
