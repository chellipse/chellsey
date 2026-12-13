// error: array type `int[3]` is not assignable
int main(void) { int a[3]; int b[3]; a = b; return 0; }
// ---
// error: array type `int[3]` is not assignable
int main(void) { int a[3]; a++; return 0; }
// ---
// error: array type `int[3]` is not assignable
int main(void) { int a[3]; a += 1; return 0; }
// ---
// error: array initializers are not yet supported
int main(void) { int a[3] = 0; return 0; }
// ---
// tbd: variable-length arrays are TBD
int main(void) { int n = 3; int a[n]; return 0; }
// ---
// tbd: zero-length arrays are not yet supported
int main(void) { int a[0]; return 0; }
// ---
// error: size of array is negative
int main(void) { int a[-2]; return 0; }
// ---
// error: array size missing
int main(void) { int a[]; return 0; }
// ---
// error: size of array is too large
int main(void) { long a[1L << 61]; return 0; }
// ---
// tbd: stack frame too large
int main(void) { char a[1L << 40]; return 0; }
// ---
// tbd: stack frame too large
int main(void) { int a[-1u]; return 0; }
// ---
// error: size of array has non-integer type `int *`
int main(void) { int *p = 0; int a[p]; return 0; }
// ---
// error: incompatible types assigning `int (*)[4]` to `int *`
int f(int *p);
int main(void) { int a[4]; return f(&a); }
// ---
// error: incompatible types assigning `int (*)[3]` to `int *`
int main(void) { int m[2][3]; int *p = m; return 0; }
// ---
// error: wrong type argument (`int *`) to unary `-`/`~`
int main(void) { int a[3]; return -a; }
// ---
// error: incompatible types assigning `int *` to `int`
int main(void) { int a[3]; int x = a; return x; }
// ---
// tbd: variable-length arrays are TBD
int f(int n, int a[n]) { return 0; }
int main(void) { return 0; }
// ---
// error: array type has incomplete element type
int f(int a[][]) { return 0; }
int main(void) { return 0; }
// ---
// error: declaration of an array of `void`
int main(void) { void a[3]; return 0; }
// ---
// error: declaration of an array of `void`
int f(void a[]);
int main(void) { return 0; }
// ---
// error: array type has incomplete element type
int main(void) { int a[][]; return 0; }
// ---
// error: array type has incomplete element type
int main(void) { int (*p)[3][]; return 0; }
// ---
// error: arithmetic on pointer to incomplete type
int main(void) { int (*p)[] = 0; p + 1; return 0; }
// ---
// error: arithmetic on pointer to incomplete type
int main(void) { int (*p)[] = 0; p[1]; return 0; }
// ---
// error: incompatible types assigning
int main(void) { int a[3]; int (*p)[4] = &a; return 0; }
// ---
// error: conflicting declaration of `f`
int f(int (*)[3]);
int f(int (*)[4]);
int main(void) { return 0; }
// ---
// error: arithmetic on pointer to incomplete type
int main(void) { int a[3]; int (*p)[] = &a; return &a - p; }
// ---
// error: arithmetic on pointer to incomplete type
int main(void) { int (*p)[] = 0; p++; return 0; }
// ---
// error: arithmetic on pointer to incomplete type
int main(void) { int (*p)[] = 0; p += 1; return 0; }
// ---
// error: arithmetic on pointer to incomplete type
/* Parameter objects have no linkage (N3220 6.2.2p6), so a definition's
   parameter keeps its own declared type rather than an earlier prototype's
   bound. */
int sum(int (*row)[4]);
int sum(int (*row)[]) { return (*(row + 0))[0]; }
int main(void) { int a[4]; a[0] = 3; return sum(&a); }
// ---
// error: incompatible types assigning `int (*)[4]` to `int (*)[3]`
/* A function has linkage (N3220 6.2.2p5), so its composite return type across
   visible redeclarations governs `return` in its body (6.2.7p4, 6.8.6.4p3). */
int (*f(void))[3];
int (*f(void))[] { int a[4]; return &a; }
int main(void) { return 0; }
// ---
// error: incompatible types assigning `int (*)[3]` to `int (*)[4]`
/* A recursive call inside a definition sees the function's composite
   parameter type even when the definition's own parameter declarator omits
   the bound (N3220 6.2.7p4). */
int sum(int (*row)[4]);
int sum(int (*row)[]) { int a[3]; return sum(&a); }
int main(void) { return 0; }
// ---
// error: incompatible types assigning `int (*)[3]` to `int (*)[4]`
/* A block-scope redeclaration composites with a visible file-scope
   declaration of the same function (N3220 6.2.7p4). */
int (*g(void))[3];
int main(void) { int (*g(void))[]; int (*p)[4] = g(); return p != 0; }
