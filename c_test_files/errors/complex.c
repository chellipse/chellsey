// error: `_Complex` needs a floating type
_Complex x;
int main(void) { return 0; }
// ---
// error: duplicate `_Complex`
_Complex _Complex double x;
int main(void) { return 0; }
// ---
// error: invalid type specifier combination
_Complex void *p;
int main(void) { return 0; }
// ---
// error: two base types in one specifier run
struct S { int a; };
_Complex struct S s;
int main(void) { return 0; }
// ---
// error: a typedef name cannot combine with other type specifiers
typedef double D;
D _Complex z;
int main(void) { return 0; }
// ---
// error: invalid operands to binary `<`
double _Complex z;
int main(void) { return z < 1; }
// ---
// error: invalid operands to binary `>=`
double _Complex z, w;
int main(void) { return z >= w; }
// ---
// error: invalid operands to binary `%`
float _Complex z;
int main(void) { return (int)(z % 2); }
// ---
// error: invalid operands to binary `<<`
double _Complex z;
int main(void) { return (int)(z << 1); }
// ---
// error: invalid operands to binary `&`
double _Complex z;
int main(void) { return (int)(z & 1); }
// ---
// error: invalid operands to binary `^`
double _Complex z;
int main(void) { return (int)(1 ^ z); }
// ---
// error: invalid operands to binary `+`
double _Complex z;
int main(void) { int *p = 0; return (p + z) != 0; }
// ---
// error: invalid operands to `%=`
double _Complex z;
int main(void) { z %= 2; return 0; }
// ---
// error: invalid operands to `|=`
long double _Complex z;
int main(void) { z |= 1; return 0; }
// ---
// error: invalid operands to `+=`
double _Complex z;
int main(void) { int *p = 0; p += z; return 0; }
// ---
// error: incompatible types assigning `int *` to `double _Complex`
int main(void) { int *p = 0; double _Complex z = p; return z != 0; }
// ---
// error: incompatible types assigning `double _Complex` to `int *`
int main(void) { double _Complex z = 1; int *p = z; return p != 0; }
// ---
// error: cannot convert `double _Complex` to `int *`
int main(void) { double _Complex z = 1; return (int *)z != 0; }
// ---
// error: cannot convert `int *` to `float _Complex`
int main(void) { float _Complex z = (float _Complex)(int *)0; return z != 0; }
// ---
// error: value used where a scalar is required
int main(void) { double _Complex z = 1; switch (z) { default: break; } return 0; }
// ---
// error: request for member `re` in something not a structure or union
int main(void) { double _Complex z = 1; return z.re != 0; }
// ---
// error: assignment of read-only lvalue of type `const double _Complex`
int main(void) { const double _Complex z = 1; z = 2; return 0; }
// ---
// error: type mismatch in conditional expression
int main(void) { double _Complex z = 1; int *p = 0; return (1 ? z : p) != 0; }
// ---
// error: `__builtin_complex` needs two operands of one real floating type
int main(void) { double _Complex z = __builtin_complex(1.0, 2.0f); return z != 0; }
// ---
// error: `__builtin_complex` needs two operands of one real floating type
int main(void) { double _Complex z = __builtin_complex(1, 2); return z != 0; }
// ---
// error: wrong type argument to `__real__`
int main(void) { int *p = 0; return __real__ p != 0; }
// ---
// error: `struct S` value used where a scalar is required
struct S { int a; } s;
int main(void) { return __imag__ s != 0; }
// ---
// tbd: `long double _Complex` multiplication and division are not yet supported (TBD)
int main(void) { long double _Complex z = 1, w = 2; return (z * w) != 2; }
// ---
// tbd: `long double _Complex` multiplication and division are not yet supported (TBD)
int main(void) { long double _Complex z = 2; return (1 / z) != 0.5; }
// ---
// tbd: `long double _Complex` multiplication and division are not yet supported (TBD)
int main(void) { float _Complex z = 2; z /= 1.0L + 1.0iL; return z != 1; }
// ---
// tbd: return values are not yet supported (TBD)
long double _Complex f(void) { return 1; }
int main(void) { return f() != 1; }
// ---
// tbd: complex integer types are not yet supported (TBD)
int main(void) { _Complex int z = 1; return __real__ z - 1; }
// ---
// tbd: imaginary integer constants (suffix `i`) are not yet supported (TBD)
int main(void) { return __imag__ 3i != 3; }
// ---
// tbd: `_Atomic` complex types are not yet supported (TBD)
int main(void) { _Atomic double _Complex z = 1; return z != 1; }
// ---
// tbd: `_Atomic` complex types are not yet supported (TBD)
int main(void) { _Atomic(float _Complex) z = 1; return z != 1; }
// ---
// tbd: compound assignment of a complex value to an atomic object is not yet supported (TBD)
int main(void) { _Atomic double d = 1; d += 1.0i; return d != 2; }
// ---
// tbd: on a complex object is not yet supported (TBD)
int main(void) { double _Complex z = 1, w; __atomic_load(&z, &w, 0); return w != 1; }
