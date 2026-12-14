// error: type of `b` defaults to `int`
// std: c17
int f(a, b) int a; { return a + b; }
int main(void) { return f(1, 2); }
// ---
// error: type of `a` defaults to `int`
// std: gnu11
int f(a) { return a; }
int main(void) { return f(1); }
// ---
// error: declaration for parameter `b` but no such parameter
// std: c17
int f(a) int a; int b; { return a; }
int main(void) { return f(1); }
// ---
// error: redeclaration of parameter `a`
// std: c17
int f(a, a) int a; { return a; }
int main(void) { return f(1, 2); }
// ---
// error: conflicting declaration of `f`
// std: c17
int f();
int f(float x);
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
// std: c17
int f();
int f(unsigned short x);
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
// std: c17
int f(a) int a; { return a; }
int f(long x);
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: c17
int f(a) int a; { return a; }
int f(char x);
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: c17
int f(a) char a; { return a; }
int f(char x);
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: c17
int f(int x);
int f(a) long a; { return (int)a; }
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: c17
int f() { return 0; }
int f(int x);
int main(void) { return 0; }
// ---
// error: parameter has `void` type
// std: c17
int f(a) void a; { return 0; }
int main(void) { return f(1); }
// ---
// error: storage class `static` is not allowed on a parameter
// std: c17
int f(a) static int a; { return a; }
int main(void) { return f(1); }
// ---
// error: old-style parameter declaration cannot have an initializer
// std: c17
int f(a) int a = 1; { return a; }
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: c23
int f();
int f(a) int a; { return a; }
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: gnu23
int f();
int f(a) int a; { return a; }
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: c23
int f(a) int a; { return a; }
int f();
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: gnu23
int f(a) int a; { return a; }
int f();
int main(void) { return f(1); }
// ---
// error: `f` takes 0 argument(s), but 1 given
// std: c23
int f();
int main(void) { return f(1); }
int f(a) int a; { return a; }
// ---
// error: conflicting declaration of `f`
// std: c23
int f(long);
int f(a) int a; { return a; }
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: c23
int f(a) char a; { return a; }
int f(char);
int main(void) { return f(1); }
// ---
// error: conflicting declaration of `f`
// std: gnu23
int f(a) int a; { return a; }
int f(int, ...);
int main(void) { return f(1, 2); }
