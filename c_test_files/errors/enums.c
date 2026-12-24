// error: incompatible types assigning `enum E1 *` to `enum E2 *`
enum E1 { A };
enum E2 { B };
int main(void) { enum E1 x = A; enum E2 *p = &x; return 0; }
// ---
// error: incompatible types assigning `enum E *` to `int *`
enum E { A };
int main(void) { enum E x = A; int *p = &x; return 0; }
// ---
// error: incompatible types assigning `int *` to `enum E *`
enum E { A };
int main(void) { int x = 0; enum E *p = &x; return 0; }
// ---
// error: declared with incomplete type `enum E`
enum E;
int main(void) { enum E x; return 0; }
// ---
// error: invalid application of `sizeof` to incomplete type `enum E`
int main(void) { enum E *p; return sizeof(enum E) + (p != 0); }
// ---
// error: redeclaration of enumerator `A`
enum E { A, A };
int main(void) { return A; }
// ---
// error: redeclaration of enumerator `A`
enum E { A };
enum F { A };
int main(void) { return A; }
// ---
// error: redeclaration of `A`
int main(void) { enum E { A = 5 }; int A = 7; return A; }
// ---
// error: redeclaration of enumerator `A`
int main(void) { int A = 7; enum E { A = 5 }; return A; }
// ---
// error: enumerator value for `A` is not an integer constant expression
int main(void) { int x = 1; enum E { A = x }; return A; }
// ---
// error: use of undeclared identifier `A`
enum E { A = A };
int main(void) { return A; }
// ---
// error: use of undeclared identifier `B`
enum E { A = B, B = 5 };
int main(void) { return A; }
// ---
// error: empty `enum` is invalid
enum E { };
int main(void) { return 0; }
// ---
// error: not representable in the underlying type `unsigned char`
enum E : unsigned char { A = 256 };
int main(void) { return 0; }
// ---
// error: not representable in the underlying type `unsigned char`
enum E : unsigned char { A = 255, B };
int main(void) { return 0; }
// ---
// error: not representable in the underlying type `unsigned int`
enum E : unsigned int { A = -1 };
int main(void) { return 0; }
// ---
// error: invalid `enum` underlying type
enum E : float { A };
int main(void) { return 0; }
// ---
// error: redefinition of `enum E`
// std: c17
enum E { A };
enum E { A };
int main(void) { return A; }
// ---
// error: conflicting redefinition of `enum E`
// std: c23
enum E { A = 1 };
enum E { A = 2 };
int main(void) { return A; }
// ---
// error: conflicting redefinition of `enum E`
// std: c23
enum E { A = 1, B = 2 };
enum E { B = 1, A = 2 };
// ---
// error: incompatible types assigning `enum E *` to `enum E *`
// std: c23
enum E : unsigned { A = 1, B = 2 };
void f(enum E *p) { enum E : int { B = 2, A = 1 } *q = p; }
// ---
// error: conflicting redefinition of `enum E`
// std: c23
enum E { A = 1, B = 2 };
enum E { C = 2, A = 1 };
// ---
// error: declared both with and without a fixed underlying type
// std: c23
enum E : int { A = 1 };
enum E { A = 1 };
int main(void) { return A; }
// ---
// error: declared both with and without a fixed underlying type
// std: c23
enum E : int;
enum E { A = 1 };
int main(void) { return A; }
// ---
// error: conflicting declaration of `f`
enum E { A };
int f(enum E e);
int f(int e);
int main(void) { return 0; }
// ---
// error: left operand of `=` is not assignable
enum E { A };
int main(void) { A = 3; return A; }
// ---
// error: lvalue required as unary `&` operand
enum E { A };
int main(void) { enum E *p = &A; return 0; }
// ---
// error: use of undeclared identifier `A`
int main(void) { { enum E { A = 5 }; } return A; }
// ---
// error: called object `A` is not a function
enum E { A };
int main(void) { return A(); }
// ---
// error: unnamed enumeration must be a definition
int main(void) { enum : int x; return 0; }
// ---
// error: use of undeclared identifier `A`
int f(enum E { A = 3 } e);
int main(void) { return f(3) + A; }
// ---
// error: `E` defined as wrong kind of tag
struct E { int a; };
enum E { A };
int main(void) { return A; }
// ---
// error: `E` defined as wrong kind of tag
enum E { A };
struct E { int a; };
int main(void) { return 0; }
// ---
// error: `E` defined as wrong kind of tag
struct E;
enum E { A };
int main(void) { return A; }
// ---
// error: `E` defined as wrong kind of tag
struct E { int a; };
int main(void) { enum E *p; return 0; }
// ---
// error: `E` defined as wrong kind of tag
enum E { A };
int main(void) { struct E *p; return 0; }
// ---
// error: member `e` has incomplete type `enum E`
struct S { enum E e; };
int main(void) { return 0; }
// ---
// error: incompatible types assigning `enum Neg *` to `unsigned int *`
// std: c17
enum Neg { A = -1 };
int main(void) { enum Neg x = A; unsigned int *p = &x; return p != 0; }
// ---
// error: incompatible types assigning `enum Wide *` to `unsigned long long *`
// std: c23
enum Wide { W = 1ULL << 40 };
int main(void) { enum Wide x = W; unsigned long long *p = &x; return p != 0; }
// ---
// error: conflicting declaration of `f`
// std: c17
enum Neg { A = -1 };
int f(enum Neg e);
int f(unsigned int e);
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum bar;
enum Big foo;
void bar(void) { switch (foo) { } }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
void f(void) { switch (foo) { } }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
void f(enum Big *p) { switch (*p) { } }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
int f(void) { return foo + 1; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
int f(void) { return -foo; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
int f(void) { if (foo) return 1; return 0; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
int f(void) { return foo ? 1 : 2; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
int f(void) { return (int)foo; }
int main(void) { return 0; }
// ---
// error: conversion to incomplete type `enum Big`
enum Big;
int f(void) { (void)(enum Big)0; return 0; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
void f(void) { foo = 1; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
void f(void) { foo += 1.0i; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `_Atomic enum Big`
enum Big;
extern _Atomic enum Big foo;
void f(void) { switch (foo) { } }
int main(void) { return 0; }
// ---
// error: invalid application of `sizeof` to incomplete type `enum Big`
enum Big;
extern enum Big foo;
int n = sizeof foo;
int main(void) { return n; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
int f(void) { return _Generic(0, int: 1, default: foo + 1); }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `enum Big`
enum Big;
extern enum Big foo;
int f(void) { return _Generic(0, int: foo, default: 1); }
int main(void) { return 0; }
// ---
// error: parameter 1 has incomplete type `enum E`
enum E;
void f(enum E e) { (void)e; }
int main(void) { return 0; }
// ---
// error: parameter 1 has incomplete type `_Atomic enum E`
enum E;
void f(_Atomic enum E e) { (void)e; }
int main(void) { return 0; }
// ---
// error: parameter 1 of `f` has incomplete type `_Atomic enum E`
enum E;
void f(_Atomic enum E);
void g(void) { f(0); }
int main(void) { return 0; }
// ---
// error: return type `_Atomic enum E` is an incomplete type
enum E;
_Atomic enum E f(void) { return 0; }
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
enum E;
void f(_Atomic enum E);
enum E { A = 1 };
void f(enum E e) { (void)e; }
int main(void) { return 0; }
// ---
// error: storage size of `e` isn't known
enum E;
void f(void) { static _Atomic enum E e; }
int main(void) { return 0; }
