// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}, b = {2, 2, 2, 2}; v4i cmp = a < b; v4u m = cmp; return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4u u = {10, 0, 0, 0}; v4u m = a + u; return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}, b = {2, 2, 2, 2}; v4u m = (v4i)(a < b); return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4u m = -a; return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
static v4i give(v4i a) { return a; }
int main(void) { v4i a = {1, 2, 3, 4}; v4u m = give(a); return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}, b = {2, 2, 2, 2}; int c = 1; v4u m = c ? (a < b) : a; return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef int v8i __attribute__((vector_size(32)));
int main(void) { v4i a = {1, 2, 3, 4}, b = {2, 2, 2, 2}; v8i m = a < b; return m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; int x = 1, y = 2; v4u m = a + (x < y); return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}, b = {2, 2, 2, 2}; v4u m = a + (a < b); return (int)m[0]; }
// ---
// error: incompatible types assigning
typedef int v4i __attribute__((vector_size(16)));
typedef unsigned int v4u __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}, b = {2, 2, 2, 2}; v4u m = __builtin_shufflevector(a < b, a >= b, 0, 1, 2, 3); return (int)m[0]; }
// ---
// error: value used where a scalar is required
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i mask = {-1, 0, -1, 0}; v4i a = {1, 2, 3, 4}, b = {10, 20, 30, 40}; v4i r = mask ? a : b; return r[0]; }
