// error: block-scope `_Thread_local` variable must also be `static` or `extern`
int main(void) { _Thread_local int x = 0; return x; }
// ---
// error: storage class `_Thread_local` is not allowed on a function declaration
_Thread_local int f(void);
int main(void) { return 0; }
// ---
// error: storage class `_Thread_local` is not allowed on a function declaration
static _Thread_local int f(void);
int main(void) { return 0; }
// ---
// error: storage class `_Thread_local` is not allowed on a function declaration
extern _Thread_local int f(void);
int main(void) { return 0; }
// ---
// error: storage class `_Thread_local` is not allowed on a function declaration
_Thread_local int f(void) { return 0; }
int main(void) { return f(); }
// ---
// error: storage class `_Thread_local` is not allowed on a function declaration
int main(void) { _Thread_local int f(void); return 0; }
// ---
// error: storage class `_Thread_local` is not allowed on a function declaration
int main(void) { extern _Thread_local int f(void); return 0; }
// ---
// error: storage class `_Thread_local` is not allowed on a function declaration
typedef int F(void);
_Thread_local F f;
int main(void) { return 0; }
// ---
// error: storage class `_Thread_local` is not allowed on a parameter
void f(_Thread_local int x);
int main(void) { return 0; }
// ---
// error: storage class specifier in a type name
struct S { _Thread_local int x; };
int main(void) { return 0; }
// ---
// error: storage class specifier in a type name
int main(void) { return (int)sizeof(_Thread_local int); }
// ---
// error: duplicate `_Thread_local`
_Thread_local _Thread_local int x;
int main(void) { return 0; }
// ---
// error: multiple storage classes in one declaration
typedef _Thread_local int T;
int main(void) { return 0; }
// ---
// error: multiple storage classes in one declaration
int main(void) { register _Thread_local int x = 0; return x; }
// ---
// error: multiple storage classes in one declaration
int main(void) { auto _Thread_local int x = 0; return x; }
// ---
// error: multiple storage classes in one declaration
static extern _Thread_local int x;
int main(void) { return 0; }
// ---
// error: thread-local declaration of `x` follows non-thread-local declaration
int x;
_Thread_local int x;
int main(void) { return 0; }
// ---
// error: non-thread-local declaration of `x` follows thread-local declaration
_Thread_local int x;
int x;
int main(void) { return 0; }
// ---
// error: non-thread-local declaration of `x` follows thread-local declaration
_Thread_local int x;
extern int x;
int main(void) { return 0; }
// ---
// error: thread-local declaration of `x` follows non-thread-local declaration
extern int x;
_Thread_local int x;
int main(void) { return 0; }
// ---
// error: non-thread-local declaration of `x` follows thread-local declaration
_Thread_local int x;
int main(void) { extern int x; return x; }
// ---
// error: thread-local declaration of `x` follows non-thread-local declaration
int x;
int main(void) { extern _Thread_local int x; return x; }
// ---
// error: static declaration of `x` follows non-static declaration
extern _Thread_local int x;
static _Thread_local int x;
int main(void) { return 0; }
// ---
// error: `x` has both `extern` and initializer
int main(void) { extern _Thread_local int x = 1; return x; }
// ---
// error: initializer element is not constant
int g = 1;
_Thread_local int x = g;
int main(void) { return x; }
// ---
// error: initializer element is not constant
_Thread_local int t;
int *p = &t;
int main(void) { return *p; }
// ---
// error: initializer element is not constant
_Thread_local int t;
int main(void) { static int *p = &t; return *p; }
// ---
// error: initializer element is not constant
_Thread_local int t;
_Thread_local int *p = &t;
int main(void) { return *p; }
// ---
// error: initializer element is not constant
_Thread_local int a[4];
int *p = a;
int main(void) { return *p; }
// ---
// error: initializer element is not constant
struct S { int a; int b; };
_Thread_local struct S s;
int *p = &s.b;
int main(void) { return *p; }
