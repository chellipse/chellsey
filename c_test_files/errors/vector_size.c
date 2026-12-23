// error: zero vector size
typedef int A __attribute__((vector_size(0)));
int main(void) { return 0; }
// ---
// error: vector size not an integral multiple of component size
typedef int B __attribute__((vector_size(3)));
int main(void) { return 0; }
// ---
// error: is negative
typedef int C __attribute__((vector_size(-16)));
int main(void) { return 0; }
// ---
// error: requires an integer constant
typedef int D __attribute__((vector_size(16.0)));
int main(void) { return 0; }
// ---
// error: number of vector components 6 not a power of two
typedef int F __attribute__((vector_size(24)));
int main(void) { return 0; }
// ---
// error: vector size not an integral multiple of component size
typedef double H __attribute__((vector_size(4)));
int main(void) { return 0; }
// ---
// error: invalid vector type for attribute `vector_size`
typedef void M __attribute__((vector_size(16)));
int main(void) { return 0; }
// ---
// error: invalid vector type for attribute `vector_size`
struct S { int x; } __attribute__((vector_size(16)));
int main(void) { return 0; }
// ---
// error: invalid vector type for attribute `vector_size`
typedef _Bool O __attribute__((vector_size(16)));
int main(void) { return 0; }
// ---
// error: invalid vector type for attribute `vector_size`
typedef int R __attribute__((vector_size(16))) __attribute__((vector_size(32)));
int main(void) { return 0; }
// ---
// error: requires an integer constant
extern int n;
typedef int T __attribute__((vector_size(n)));
int main(void) { return 0; }
// ---
// error: number of vector components 1152921504606846976 exceeds 2147483646
typedef int U __attribute__((vector_size(1LL << 62)));
int main(void) { return 0; }
// ---
// error: invalid operands to binary
typedef int v4i __attribute__((vector_size(16)));
typedef int v2i __attribute__((vector_size(8)));
int main(void) { v4i a = {1, 2, 3, 4}; v4i b = a + (v2i){1, 2}; return b[0]; }
// ---
// error: invalid operands to binary
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; return (a < (int *)0) != 0; }
// ---
// error: excess elements in array initializer
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4, 5}; return a[0]; }
// ---
// error: array subscript is not an integer
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; return a[1.5]; }
// ---
// error: last argument must be an integer vector
typedef int v4i __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v2d b = __builtin_shuffle(a, (v2d){0, 0}); return (int)b[0]; }
// ---
// error: number of elements of the first argument vector and the second argument vector type should be the same
typedef int v4i __attribute__((vector_size(16)));
typedef double v2d __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4i b = __builtin_convertvector(a, v2d); return b[0]; }
// ---
// error: which has different size
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; int *p = (int *)a; return *p; }
// ---
// error: wrong number of arguments specified for `vector_size` attribute
typedef int P __attribute__((vector_size(16, 32)));
int main(void) { return 0; }
// ---
// error: wrong number of arguments specified for `vector_size` attribute
typedef int Q __attribute__((vector_size()));
int main(void) { return 0; }
