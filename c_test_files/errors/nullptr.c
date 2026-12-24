// error: incompatible types assigning `nullptr_t` to `int`
int main(void) { int x = nullptr; return x; }
// ---
// error: incompatible types assigning `nullptr_t` to `long`
int main(void) { long x = nullptr; return x; }
// ---
// error: comparison of incompatible types `nullptr_t` and `int`
int main(void) { return nullptr == 1; }
// ---
// error: comparison of incompatible types `nullptr_t` and `bool`
int main(void) { return nullptr == (_Bool)1; }
// ---
// error: invalid operands to binary `+` (`nullptr_t` and `int`)
int main(void) { int *p = nullptr + 1; return p == 0; }
// ---
// error: invalid operands to binary `-` (`int *` and `nullptr_t`)
int main(void) { int *p = 0; return p - nullptr; }
// ---
// error: comparison of incompatible types `nullptr_t` and `int *`
int main(void) { int *p = 0; return nullptr < p; }
// ---
// error: comparison of incompatible types `nullptr_t` and `nullptr_t`
int main(void) { return nullptr < nullptr; }
// ---
// error: invalid type argument of unary `*` (have `nullptr_t`)
int main(void) { return *nullptr; }
// ---
// error: wrong type argument (`nullptr_t`) to unary `-`/`~`
int main(void) { return -nullptr; }
// ---
// error: cannot convert `nullptr` to `int`
int main(void) { return (int)nullptr; }
// ---
// error: type mismatch in conditional expression (`nullptr_t` vs `int`)
int main(void) { int *p = 1 ? nullptr : 0; return p == 0; }
// ---
// error: size of array has non-integer type `nullptr_t`
int main(void) { int a[nullptr]; return 0; }
// ---
// error: case label is not an integer constant expression
int main(void) { switch (1) { case nullptr: return 1; } return 0; }
// ---
// error: invalid type argument of unary `*` (have `nullptr_t`)
int main(void) { return *(1 ? nullptr : nullptr); }
// ---
// error: comparison of incompatible types `nullptr_t` and `nullptr_t`
int main(void) { return (1 ? nullptr : nullptr) < (0 ? nullptr : nullptr); }
