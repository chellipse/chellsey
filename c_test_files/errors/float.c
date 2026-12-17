// error: case label is not an integer constant expression
int main(void) { switch (1) { case 1.5: return 1; } return 0; }
// ---
// error: case label is not an integer constant expression
/* only a floating constant *immediately* cast is allowed (6.6p6) */
int main(void) { switch (1) { case (int)(1.5 + 1.0): return 1; } return 0; }
// ---
// error: case label is not an integer constant expression
int main(void) { switch (1) { case (int)-1.5: return 1; } return 0; }
// ---
// error: expression in static assertion has non-integer type `double`
int main(void) { _Static_assert(1.5, ""); return 0; }
// ---
// error: floating constant `10000000000` is out of range of `int`
int main(void) { _Static_assert((int)1e10, ""); return 0; }
// ---
// error: size of array has non-integer type `double`
int main(void) { int a[1.5]; return 0; }
// ---
// error: switch quantity is not an integer
int main(void) { switch (1.5) { default: return 1; } }
// ---
// error: invalid operands to binary `%` (`double` and `int`)
int main(void) { return 1.5 % 2; }
// ---
// error: invalid operands to binary `<<` (`double` and `int`)
int main(void) { return 1.5 << 1; }
// ---
// error: invalid operands to binary `&` (`int` and `float`)
int main(void) { float f = 1; return 3 & f; }
// ---
// error: wrong type argument (`double`) to unary `-`/`~`
int main(void) { return ~1.5; }
// ---
// error: invalid operands to binary `+` (`double *` and `double`)
int main(void) { double a[2]; return *(a + 1.5) != 0; }
// ---
// error: invalid operands to binary `<` (`int *` and `double`)
int main(void) { int x; return &x < 1.0; }
// ---
// error: pointer value used where a floating-point value was expected
int main(void) { int x; double d = (double)&x; return d != 0; }
// ---
// error: cannot convert a floating-point value to a pointer type
int main(void) { int *p = (int *)1.5; return p != 0; }
// ---
// error: incompatible types assigning `double` to `int *`
int main(void) { int *p = 1.5; return p != 0; }
// ---
// error: incompatible types assigning `int *` to `float`
int main(void) { int x; float f = &x; return f != 0; }
// ---
// error: invalid operands to `%=` (`double` and `int`)
int main(void) { double d = 1.0; d %= 2; return 0; }
// ---
// error: invalid operands to `<<=` (`int` and `double`)
int main(void) { int i = 1; i <<= 1.0; return i; }
// ---
// error: invalid operands to `+=` (`double *` and `double`)
int main(void) { double a[2]; double *p = a; p += 1.0; return 0; }
// ---
// error: type mismatch in conditional expression (`double` vs `int *`)
int main(void) { int x; return *(1 ? 1.0 : &x); }
// ---
// error: incompatible types assigning `nullptr_t` to `double`
// std: c23
int main(void) { double d = nullptr; return d != 0; }
// ---
// error: invalid suffix `fl` on floating constant
int main(void) { return 1.0fl != 0; }
// ---
// error: invalid floating constant
int main(void) { return 1e+ != 0; }
// ---
// error: hexadecimal floating constants require a `p` exponent
int main(void) { return 0x1.8 != 0; }
// ---
// error: invalid type specifier combination
int main(void) { long long double x = 1.0; return x != 0; }
// ---
// error: invalid type specifier combination
int main(void) { unsigned long double x = 1.0; return x != 0; }
// ---
// error: invalid type specifier combination
int main(void) { short double x = 1.0; return x != 0; }
// ---
// error: `long double` constant is out of range of `int`
int main(void) { _Static_assert((int)1e10L, ""); return 0; }
// ---
// error: `long double` constant is out of range of `unsigned char`
int main(void) { switch (0) { case (unsigned char)256.0L: return 1; } return 0; }
// ---
// error: case label is not an integer constant expression
int main(void) { switch (1) { case (int)(1.5L + 1): return 1; } return 0; }
// ---
// error: switch quantity is not an integer
int main(void) { switch (1.5L) { default: return 1; } }
// ---
// error: size of array has non-integer type `long double`
int main(void) { int a[2.0L]; return 0; }
// ---
// error: invalid operands to binary `%` (`long double` and `int`)
int main(void) { return 1.5L % 2; }
// ---
// error: wrong type argument (`long double`) to unary `-`/`~`
int main(void) { return ~1.5L; }
// ---
// error: invalid operands to binary `+` (`long double *` and `long double`)
int main(void) { long double a[2]; return *(a + 1.0L) != 0; }
// ---
// error: pointer value used where a floating-point value was expected
int main(void) { int x; long double d = (long double)&x; return d != 0; }
// ---
// error: cannot convert a floating-point value to a pointer type
int main(void) { int *p = (int *)1.5L; return p != 0; }
// ---
// error: incompatible types assigning `long double` to `int *`
int main(void) { int *p = 1.5L; return p != 0; }
// ---
// error: invalid operands to `<<=` (`int` and `long double`)
int main(void) { int i = 1; i <<= 1.0L; return i; }
// ---
// error: invalid floating constant
int main(void) { return 1e+L != 0; }
// ---
// error: invalid suffix `Lf` on floating constant
int main(void) { return 1.0Lf != 0; }
// ---
// tbd: floating constant suffix `df` is not yet supported (TBD)
int main(void) { return 1.0df != 0; }
// ---
// tbd: floating constant suffix `DD` is not yet supported (TBD)
int main(void) { return 1.0DD != 0; }
// ---
// tbd: floating constant suffix `dl` is not yet supported (TBD)
int main(void) { return 1.0dl != 0; }
// ---
// tbd: floating constant suffix `f32` is not yet supported (TBD)
int main(void) { return 1.0f32 != 0; }
// ---
// tbd: floating constant suffix `i` is not yet supported (TBD)
int main(void) { return 1.0i != 0; }
// ---
// tbd: `sizeof` of a variable length array is not yet supported (TBD)
/* not an integer constant expression: the cast's operand is a comparison */
int main(void) { int a[(int)(1.5 > 1)]; return sizeof a != sizeof(int); }
