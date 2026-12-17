// error: `_Atomic` applied to a qualified type
int main(void) { _Atomic(const int) x = 0; return x; }
// ---
// error: `_Atomic` applied to a qualified type
int main(void) { _Atomic(volatile int) x = 0; return x; }
// ---
// error: `_Atomic` applied to a qualified type
int main(void) { _Atomic(_Atomic int) x = 0; return x; }
// ---
// error: `_Atomic` applied to a qualified type
int main(void) { _Atomic(int * restrict) p = 0; return p != 0; }
// ---
// error: `_Atomic` applied to a qualified type
typedef const int CI;
int main(void) { _Atomic(CI) x = 0; return x; }
// ---
// error: `_Atomic`-qualified array type
int main(void) { _Atomic(int[3]) a; (void)a; return 0; }
// ---
// error: `_Atomic`-qualified array type
typedef int A3[3];
int main(void) { _Atomic A3 a; (void)a; return 0; }
// ---
// error: `_Atomic`-qualified function type
_Atomic(int(void)) *fp;
int main(void) { (void)fp; return 0; }
// ---
// error: `_Atomic`-qualified function type
typedef int Fn(void);
_Atomic Fn *fp;
int main(void) { (void)fp; return 0; }
// ---
// error: bit-field `x` has atomic type
struct S { _Atomic int x : 3; };
int main(void) { return 0; }
// ---
// error: incompatible types assigning `_Atomic int *` to `int *`
int main(void) { _Atomic int x = 1; int *p = &x; return *p; }
// ---
// error: incompatible types assigning `int *` to `_Atomic int *`
int main(void) { int x = 1; _Atomic int *p = &x; return *p; }
// ---
// error: assignment of read-only lvalue of type `const _Atomic int`
int main(void) { const _Atomic int x = 1; x = 2; return x; }
// ---
// error: conflicting declaration of `f`
void f(_Atomic int);
void f(int x) { (void)x; }
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
// std: c17
_Atomic int f(void);
int f(void) { return 0; }
int main(void) { return 0; }
// ---
// tbd: atomic access to 16-byte `_Atomic struct S16` is not yet supported (TBD)
struct S16 { long long a; long long b; };
int main(void) { _Atomic struct S16 s = { 1, 2 }; struct S16 t = s; return (int)t.a; }
// ---
// error: cannot modify read-only object in `__atomic_store_n`
int main(void) { const _Atomic int x = 1; __atomic_store_n(&x, 2, __ATOMIC_SEQ_CST); return x; }
// ---
// error: first argument to `__atomic_load_n` must be a pointer
int main(void) { return __atomic_load_n(42, __ATOMIC_SEQ_CST); }
// ---
// error: invalid operand type `float` for `__atomic_fetch_add`
int main(void) { float f = 1.0f; return __atomic_fetch_add(&f, 1, __ATOMIC_SEQ_CST) != 0; }
// ---
// tbd: atomic access to 16-byte `_Atomic struct S16` is not yet supported (TBD)
struct S16 { long long a; long long b; };
int main(void) { _Atomic struct S16 s = { 1, 2 }; struct S16 r; __atomic_load(&s, &r, __ATOMIC_SEQ_CST); return (int)r.a; }
