// error: requires at least three arguments
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4i r = __builtin_shufflevector(a, a); return r[0]; }
// ---
// error: arguments must be vectors
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4i r = __builtin_shufflevector(a, 3, 2, 1, 0); return r[0]; }
// ---
// error: arguments must be vectors
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; int x = 0; v4i r = __builtin_shufflevector(a, x, 0, 1, 2, 3); return r[0]; }
// ---
// error: must have the same element type
typedef int v4i __attribute__((vector_size(16)));
typedef float v4f __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4f f = {1, 2, 3, 4}; v4i r = __builtin_shufflevector(a, f, 0, 1, 2, 3); return r[0]; }
// ---
// error: element index is not an integer constant
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; int i = 2; v4i r = __builtin_shufflevector(a, a, i, 0, 0, 0); return r[0]; }
// ---
// error: element index is not an integer constant
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4i r = __builtin_shufflevector(a, a, 0, 1, 2, 1.5); return r[0]; }
// ---
// error: invalid element index `8` to `__builtin_shufflevector`
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4i r = __builtin_shufflevector(a, a, 8, 0, 0, 0); return r[0]; }
// ---
// error: invalid element index `-2` to `__builtin_shufflevector`
typedef int v4i __attribute__((vector_size(16)));
int main(void) { v4i a = {1, 2, 3, 4}; v4i r = __builtin_shufflevector(a, a, -2, 0, 0, 0); return r[0]; }
