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
int sum(int (*row)[4]);
int sum(int (*row)[]) { return (*(row + 0))[0]; }
int main(void) { int a[4]; a[0] = 3; return sum(&a); }
