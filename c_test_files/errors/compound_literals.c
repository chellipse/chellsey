// error: compound literal of incomplete type
struct s;
int main(void) { return (struct s){1}.a; }
// ---
// error: compound literal of function type
int main(void) { return ((int(void)){0})(1); }
// ---
// error: compound literal of `void` type
int main(void) { (void){0}; return 0; }
// ---
// error: excess elements in array initializer
int main(void) { return (int[2]){1, 2, 3}[0]; }
// ---
// error: excess elements in struct initializer
struct s { int a; };
int main(void) { struct s v = (struct s){1, 2}; return v.a; }
// ---
// error: excess elements in scalar initializer
int main(void) { return (int){1, 2}; }
// ---
// error: compound literal has variable length array type
int main(void) { int n = 3; return ((int[n]){1})[0]; }
// ---
// error: initializer element is not constant
int n;
int *p = (int[]){n};
int main(void) { return p[0]; }
// ---
// error: initializer element is not constant
int x = ((int[]){1, 2})[0];
int main(void) { return x; }
// ---
// error: initializer element is not constant
int main(void) { static int *p = (int[]){1}; return p[0]; }
// ---
// error: initializer element is not constant
short cl = (_Atomic int){ 77 };
int main(void) { return cl; }
// ---
// error: initializer element is not constant
int main(void) { static short cl = (_Atomic int){ 77 }; return cl; }
// ---
// error: initializer element is not constant
short cl = (int){ 77 };
int main(void) { return cl; }
// ---
// error: initializer element is not constant
int main(void) { int n = 1; int x = (static int){ n }; return x; }
// ---
// error: assignment of read-only lvalue
int main(void) { (const int){1} = 2; return 0; }
// ---
// error: is not assignable
int main(void) { (int[]){1} = (int[]){2}; return 0; }
// ---
// error: invalid initializer: an array needs a braced list
int main(void) { int a[2] = (int[]){1, 2}; return a[0]; }
// ---
// error: invalid initializer: array of size 2 initialized from compound literal of size 1
int a[2] = (int[]){1};
int main(void) { return a[0]; }
// ---
// error: invalid initializer: array of size 2 initialized from compound literal of size 3
char s[2] = (char[]){"hi"};
int main(void) { return s[0]; }
// ---
// error: invalid initializer for array `a`
short a[] = (int[2]){1, 2};
int main(void) { return a[0]; }
// ---
// error: incompatible types assigning `const int **` to `int *`
int *a[2] = (const int *[2]){0, 0};
int main(void) { return a[0] != 0; }
// ---
// error: `static` compound literal requires C23
// std: c17
int main(void) { int *p = (static int[]){1}; return p[0]; }
// ---
// error: compound literal implicitly auto and declared `_Thread_local`
int main(void) { int *p = (thread_local int[]){1}; return p[0]; }
// ---
// error: compound literal implicitly auto and declared `_Thread_local`
void f(void) { static int x = (thread_local int){1}; (void)x; }
int main(void) { f(); return 0; }
// ---
// error: compound literal implicitly auto and declared `_Thread_local`
void f(void) { static short x = {(thread_local int){1}}; (void)x; }
int main(void) { f(); return 0; }
// ---
// error: compound literal implicitly auto and declared `_Thread_local`
struct B { int x:2; };
void f(void) { static struct B b = {(thread_local int){1}}; (void)b; }
int main(void) { f(); return 0; }
// ---
// error: compound literal implicitly auto and declared `_Thread_local`
void f(void) { static int a[] = (thread_local int[2]){1, 2}; (void)a; }
int main(void) { f(); return 0; }
// ---
// error: `static` compound literal requires C23
// std: c17
void f(void) { static int x = (static int){1}; (void)x; }
int main(void) { f(); return 0; }
// ---
// error: address of a `register` object requested
// std: c23
int main(void) { int *p = &(register int){1}; return *p; }
// ---
// error: address of a `register` object requested
// std: c23
int main(void) { const int *p = &(register constexpr int){1}; return *p; }
// ---
// error: `register` storage class is not allowed at file scope
// std: c23
int g = (register int){1};
int main(void) { return g; }
// ---
// error: multiple storage classes in one declaration
// std: c23
int main(void) { return (static thread_local constexpr int){1}; }
// ---
// error: assignment of read-only lvalue of type `const int`
// std: c23
int main(void) { (constexpr int){1} = 2; return 0; }

