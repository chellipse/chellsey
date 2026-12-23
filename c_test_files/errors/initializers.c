// error: excess elements in array initializer
int main(void) { int a[2] = {1, 2, 3}; return a[0]; }
// ---
// error: excess elements in array initializer
int main(void) { int a[2][2] = {{1, 2}, {3, 4}, {5}}; return a[0][0]; }
// ---
// error: excess elements in array initializer
int main(void) { int a[2] = {[1] = 1, 2}; return a[0]; }
// ---
// error: excess elements in scalar initializer
int main(void) { int x = {1, 2}; return x; }
// ---
// error: excess elements in scalar initializer
int main(void) { int a[2][2] = {1, {2, 3}, 4}; return a[0][0]; }
// ---
// error: array index in initializer exceeds array bounds
int main(void) { int a[2] = {[2] = 1}; return a[0]; }
// ---
// error: array index in initializer exceeds array bounds
int main(void) { int a[2] = {[-1] = 1}; return a[0]; }
// ---
// error: array index in initializer exceeds array bounds
int main(void) { int a[2][2] = {[0][2] = 1}; return a[0][0]; }
// ---
// error: nonconstant array index in initializer
int main(void) { int n = 1; int a[3] = {[n] = 1}; return a[0]; }
// ---
// error: array index in initializer not of integer type
int main(void) { int a[3] = {[(int *)0] = 1}; return a[0]; }
// ---
// error: array index in non-array initializer
int main(void) { int x = {[0] = 1}; return x; }
// ---
// error: array index in non-array initializer
int main(void) { int a[2] = {[0][0] = 1}; return a[0]; }
// ---
// error: field name not in record or union initializer
int main(void) { int a[2] = {.x = 1}; return a[0]; }
// ---
// error: field name not in record or union initializer
int main(void) { int x = {.x = 1}; return x; }
// ---
// error: incompatible types assigning `int` to `int *`
int main(void) { int *p = {{5}}; return 0; }
// ---
// error: invalid initializer
int main(void) { int a[2] = 5; return a[0]; }
// ---
// error: invalid initializer
int main(void) { int a[2]; int b[2] = a; return b[0]; }
// ---
// error: zero or negative size array
int main(void) { int a[] = {}; return 0; }
// ---
// error: incompatible types assigning `int *` to `int`
int main(void) { int x = 0; int a[2] = {&x}; return a[0]; }
// ---
// error: incompatible types assigning `int` to `int *`
int main(void) { int *p[1] = {{5}}; return 0; }
// ---
// error: void value not ignored
void f(void);
int main(void) { int a[1] = {f()}; return a[0]; }
// ---
// error: expected '}'
int main(void) { int a[2] = {1 2}; return a[0]; }
// ---
// error: expected '='
int main(void) { int a[2] = {[0] 1}; return a[0]; }
// ---
// error: expected '='
int main(void) { int a[2] = {[0]}; return a[0]; }
// ---
// error: empty index range
int main(void) { int a[4] = {[3 ... 1] = 1}; return a[0]; }
// ---
// error: range in initializer exceeds array bounds
int main(void) { int a[4] = {[0 ... 4] = 1}; return a[0]; }
// ---
// error: invalid application of `sizeof` to incomplete type `unsigned long[]`
int main(void) { unsigned long a[] = {sizeof a}; return a[0] != 0; }
// ---
// error: invalid application of `sizeof` to incomplete type `int[]`
int main(void) { int a[] = {[sizeof(a) / sizeof(int)] = 1}; return a[0]; }
