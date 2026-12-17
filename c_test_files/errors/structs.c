// error: has no member named `y`
struct p { int x; };
int main(void) { struct p a; a.x = 0; return a.y; }
// ---
// error: request for member `x` in something not a structure or union
int main(void) { int i = 0; return i.x; }
// ---
// error: invalid type argument of `->`
struct p { int x; };
int main(void) { struct p a; a.x = 0; return a->x; }
// ---
// error: invalid type argument of `->`
struct p { int x; };
int main(void) { int *q = 0; return q->x; }
// ---
// error: storage size of `x` isn't known
struct q;
int main(void) { struct q x; return 0; }
// ---
// error: storage size of `x` isn't known
typedef struct q Q;
int main(void) { Q x; return 0; }
// ---
// error: `struct p` has no member named `x`
typedef int T;
struct p { T T; };
int main(void) { struct p a; a.T = 1; T b = 2; struct p *q = &a; return q->x + b; }
// ---
// error: invalid use of incomplete type `struct q`
struct q;
int f(struct q *p) { return p->x; }
int main(void) { return 0; }
// ---
// error: invalid use of incomplete type `struct q`
struct q;
void g(struct q *a, struct q *b) { *a = *b; }
int main(void) { return 0; }
// ---
// error: redefinition of `struct p`
// std: c17
struct p { int x; };
struct p { int x; };
int main(void) { return 0; }
// ---
// error: redefinition of `struct p`
struct p { int x; };
struct p { long x; };
int main(void) { return 0; }
// ---
// error: nested redefinition of `struct p`
struct p { struct p { int x; } y; };
int main(void) { return 0; }
// ---
// error: defined as wrong kind of tag
struct p { int x; };
int main(void) { union p *u = 0; return u != 0; }
// ---
// error: defined as wrong kind of tag
struct p;
union p { int x; };
int main(void) { return 0; }
// ---
// error: duplicate member `x`
struct p { int x; long x; };
int main(void) { return 0; }
// ---
// error: duplicate member `a`
struct p { int a; union { int a; long b; }; };
int main(void) { return 0; }
// ---
// error: member `self` has incomplete type
struct p { int x; struct p self; };
int main(void) { return 0; }
// ---
// error: member `v` has incomplete type
struct p { int x; void v; };
int main(void) { return 0; }
// ---
// error: member `f` declared as a function
struct p { int x; int f(void); };
int main(void) { return 0; }
// ---
// error: flexible array member not at end of struct
struct p { int n; int data[]; int after; };
int main(void) { return 0; }
// ---
// error: flexible array member in union
union p { int n; int data[]; };
int main(void) { return 0; }
// ---
// error: flexible array member in a struct with no named members
struct p { int data[]; };
int main(void) { return 0; }
// ---
// error: incompatible types assigning `int` to `struct p`
struct p { int x; };
int main(void) { struct p a; a = 1; return 0; }
// ---
// error: incompatible types assigning `struct r` to `struct p`
struct p { int x; };
struct r { int x; };
int main(void) { struct p a; struct r b; b.x = 1; a = b; return a.x; }
// ---
// error: incompatible types assigning `struct r` to `struct p`
struct p { int x; };
struct r { int x; };
int main(void) { struct r b; b.x = 1; struct p a = b; return a.x; }
// ---
// error: incompatible types assigning `struct r *` to `struct p *`
struct p { int x; };
struct r { int x; };
int main(void) { struct r b; struct p *a = &b; return 0; }
// ---
// error: value used where a scalar is required
struct p { int x; };
int main(void) { struct p a; a.x = 0; if (a) return 1; return 0; }
// ---
// error: value used where a scalar is required
struct p { int x; };
int main(void) { struct p a, b; a.x = b.x = 0; return a == b; }
// ---
// error: conversion to non-scalar type `struct p` requested
struct p { int x; };
int main(void) { int i = 0; struct p a = (struct p)i; return a.x; }
// ---
// error: assignment of read-only lvalue of type `const struct p`
struct p { int x; };
int main(void) { const struct p a; struct p b; b.x = 0; a = b; return 0; }
// ---
// error: assignment of read-only lvalue of type `const int`
struct p { int x; };
int main(void) { struct p b; const struct p *c = &b; c->x = 1; return 0; }
// ---
// error: which has a read-only member
struct p { const int x; int y; };
int main(void) { struct p a, b; b.y = 0; a = b; return 0; }
// ---
// error: which has a read-only member
struct in { const int x; };
struct p { int y; struct in i; };
int main(void) { struct p a, b; b.y = 0; a = b; return 0; }
// ---
// error: left operand of `=` is not assignable
struct p { int x; };
int main(void) { struct p a, b; b.x = 1; (a = b).x = 2; return 0; }
// ---
// error: lvalue required as unary `&` operand
struct p { int x; };
int main(void) { struct p a, b; b.x = 1; int *q = &(a = b).x; return *q; }
// ---
// error: type mismatch in conditional expression
struct p { int x; };
int main(void) { struct p a; a.x = 1; int i = 0; return (i ? a : i).x; }
// ---
// error: `return` with a value in a function returning `void`
struct p { int x; };
void f(struct p *a) { return *a; }
int main(void) { return 0; }
// ---
// error: has no member named `z`
struct p { int x; };
int main(void) { return __builtin_offsetof(struct p, z); }
// ---
// tbd: C23 compatibility of same-tag records from different scopes
struct p { int x; };
int f(struct p *q) {
    struct p { int x; } *r = q;
    return r->x;
}
int main(void) { struct p a; a.x = 0; return f(&a); }
// ---
// error: incompatible types assigning `struct p *` to `struct p *`
// std: c17
struct p { int x; };
int f(struct p *q) {
    struct p { int x; } *r = q;
    return r->x;
}
int main(void) { struct p a; a.x = 0; return f(&a); }
// ---
// error: parameter 1 has incomplete type `struct p`
struct p;
int f(struct p a) { return 0; }
int main(void) { return 0; }
// ---
// error: return type `struct p` is an incomplete type
struct p;
struct p f(void) { for (;;) {} }
int main(void) { return 0; }
// ---
// error: calling `f` with incomplete return type `struct p`
struct p;
struct p f(void);
int main(void) { f(); return 0; }
// ---
// error: calling `fp` with incomplete return type `struct p`
struct p;
struct p (*fp)(void);
int main(void) { fp(); return 0; }
// ---
// error: parameter 2 of `g` has incomplete type `union u`
union u;
struct p { int x; };
void g(int, union u);
int main(void) { union u *q = 0; g(1, *q); return 0; }
// ---
// error: incompatible types assigning `struct r` to `struct p`
struct p { int x; };
struct r { int x; };
int f(struct p a) { return a.x; }
int main(void) { struct r b; b.x = 1; return f(b); }
// ---
// error: incompatible types assigning `int` to `struct p`
struct p { int x; };
struct p f(void) { return 1; }
int main(void) { return f().x; }
// ---
// error: value used where a scalar is required
struct p { int x; };
struct p f(void) { struct p a; a.x = 1; return a; }
int main(void) { return f(); }
// ---
// tbd: structures or unions without named members are not yet supported (TBD)
struct p { };
int main(void) { return 0; }
// ---
// tbd: `packed` attribute is not yet supported (TBD)
struct __attribute__((packed)) p { char c; int i; };
int main(void) { return 0; }
// ---
// tbd: `packed` attribute is not yet supported (TBD)
struct p { char c; int i; } __attribute__((packed));
int main(void) { return 0; }
// ---
// tbd: `packed` attribute is not yet supported (TBD)
struct [[gnu::packed]] p { char c; int i; };
int main(void) { return 0; }
// ---
// error: excess elements in struct initializer
struct p { int x; };
int main(void) { struct p a = { 1, 2 }; return a.x; }
// ---
// error: excess elements in union initializer
union u { int i; char c; };
int main(void) { union u a = { 1, 2 }; return a.i; }
// ---
// error: excess elements in union initializer
union u { int i; char c; };
int main(void) { union u a = { .c = 1, 2 }; return a.i; }
// ---
// error: `struct p` has no member named `z`
struct p { int x; };
int main(void) { struct p a = { .z = 1 }; return a.x; }
// ---
// error: array index in non-array initializer
struct p { int x; };
int main(void) { struct p a = { [0] = 1 }; return a.x; }
// ---
// error: field name not in record or union initializer
int main(void) { int a[2] = { .x = 1 }; return a[0]; }
// ---
// error: incompatible types assigning `struct q` to `int`
struct p { int x; };
struct q { int y; };
int main(void) { struct q b = { 1 }; struct p a = { b }; return a.x; }
// ---
// error: incompatible types assigning `struct q` to `struct p`
struct p { int x; };
struct q { int y; };
int main(void) { struct q b = { 1 }; struct p a = b; return a.x; }
// ---
// error: non-static initialization of a flexible array member
struct b { int n; int d[]; };
int main(void) { struct b x = { 1, { 2 } }; return x.n; }
// ---
// error: excess elements in scalar initializer
struct p { int x; };
int main(void) { struct p a = { { 1, 2 } }; return a.x; }
