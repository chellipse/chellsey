// error: multiple storage classes in one declaration
int main(void) { auto register int x = 1; return x; }
// ---
// error: multiple storage classes in one declaration
int main(void) { register register int x = 1; return x; }
// ---
// error: `auto` storage class is not allowed at file scope
auto int x;
int main(void) { return 0; }
// ---
// error: `register` storage class is not allowed at file scope
register int x;
int main(void) { return 0; }
// ---
// error: storage class `register` is not allowed on a function declaration
int main(void) { register int f(void); return 0; }
// ---
// error: storage class `auto` is not allowed on a function declaration
int main(void) { auto int f(void); return 0; }
// ---
// error: storage class `auto` is not allowed on a parameter
int f(auto int x) { return x; }
int main(void) { return f(1); }
// ---
// error: storage class `extern` is not allowed on a parameter
int f(extern int x) { return x; }
int main(void) { return f(1); }
// ---
// error: storage class `static` is not allowed on a parameter
int f(static int x) { return x; }
int main(void) { return f(1); }
// ---
// error: address of a `register` object requested
int main(void) { register int x = 1; return *&x; }
// ---
// error: address of a `register` object requested
int f(register int x) { return *&x; }
int main(void) { return f(1); }
// ---
// error: address of a `register` object requested
int main(void) { register int a[3]; int (*p)[3] = &a; return 0; }
// ---
// error: cannot decay a `register` array to a pointer
int main(void) { register int a[3]; return a[0]; }
// ---
// error: storage class specifier in a type name
int main(void) { return (register int)1; }
// ---
// error: storage class specifier in a type name
int main(void) { return (int)sizeof(register int); }
