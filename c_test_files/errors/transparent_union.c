// error: incompatible types assigning
typedef union { int *i; char *s; } U __attribute__((transparent_union));
int f(U);
int g(long *p) { return f(p); }
// ---
// error: incompatible types assigning
typedef union { int *i; char *s; } U __attribute__((transparent_union));
int f(U);
int g(int n) { return f(n); }
// ---
// error: incompatible types assigning
typedef union U { int *i; char *s; } T __attribute__((transparent_union));
int f(union U);
int g(int *p) { return f(p); }
// ---
// error: incompatible types assigning
union __attribute__((transparent_union)) U { int i; unsigned u; };
int f(union U);
int g(short s) { return f(s); }
// ---
// error: incompatible types assigning
union __attribute__((transparent_union)) U { int i; long l; };
int f(union U);
int g(long l) { return f(l); }
// ---
// error: incompatible types assigning
union __attribute__((transparent_union)) U { int *p; char *c; };
void f(union U u, int *p) { u = p; }
