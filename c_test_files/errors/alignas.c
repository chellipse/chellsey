// error: requested alignment 2 is less than natural alignment 4
int main(void) { _Alignas(2) int x = 0; return x; }
// ---
// error: requested alignment 1 is less than natural alignment 4
int main(void) { _Alignas(char) int x = 0; return x; }
// ---
// error: requested alignment 4 is less than natural alignment 8
int main(void) { _Alignas(4) char c = 0, *p = &c; return *p; }
// ---
// error: requested alignment 3 is not a power of two
int main(void) { _Alignas(3) char x = 0; return x; }
// ---
// error: requested alignment 4 is less than natural alignment 8
struct B { alignas(4) long v; };
int main(void) { struct B b; return (int)sizeof b; }
// ---
// error: requested alignment is negative
int main(void) { _Alignas(-4) int x = 0; return x; }
// ---
// error: alignment is not an integer constant expression
int main(void) { int n = 16; _Alignas(n) int x = 0; return x; }
// ---
// error: alignment specifier is not allowed on a typedef
typedef _Alignas(16) int T;
int main(void) { return 0; }
// ---
// error: alignment specifier is not allowed on a typedef
typedef _Alignas(0) int T;
int main(void) { return 0; }
// ---
// error: alignment specifier is not allowed on a `register` declaration
int main(void) { register _Alignas(16) int x = 0; return x; }
// ---
// error: alignment specifier is not allowed on a `register` declaration
int main(void) { register _Alignas(0) int x = 0; return x; }
// ---
// error: alignment specifier is not allowed on a function declaration
_Alignas(16) int f(void);
int main(void) { return 0; }
// ---
// error: alignment specifier is not allowed on a function
_Alignas(16) int f(void) { return 0; }
int main(void) { return 0; }
// ---
// error: alignment specifier is not allowed on a parameter
int f(_Alignas(16) int x) { return x; }
int main(void) { return 0; }
// ---
// error: alignment specifier is not allowed in a type name
int main(void) { return (int)sizeof(_Alignas(16) int); }
// ---
// error: alignment specifier is not allowed in a type name
int main(void) { return (_Alignas(16) int)1; }
// ---
// error: invalid application of `alignas` to incomplete type
int main(void) { _Alignas(int[]) int x = 0; return x; }
// ---
// error: invalid application of `alignas` to a function type
int main(void) { _Alignas(int(void)) int x = 0; return x; }
// ---
// error: requested alignment 536870912 of a local object exceeds maximum 268435456
int main(void) { _Alignas(536870912) int x = 0; return x; }
// ---
// error: requested alignment 2 is less than natural alignment 8 of the object
_Alignas(2) long x = 1;
int main(void) { return (int)x; }
// ---
// error: requested alignment 2 is less than natural alignment 8 of the object
int main(void) { static _Alignas(2) long x = 1; return (int)x; }
// ---
// error: requested alignment 2 is less than natural alignment 8 of the object
_Alignas(2) _Thread_local long x = 1;
int main(void) { return (int)x; }
// ---
// error: requested alignment 2 is less than natural alignment 8 of the object
long x;
_Alignas(2) long x;
int main(void) { return (int)x; }
