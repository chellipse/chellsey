// error: excess elements in scalar initializer
int main(void) { int x = {1, 2}; return x; }
// ---
// error: array index in non-array initializer
int main(void) { int x = {[0] = 1}; return x; }
// ---
// error: field name not in record or union initializer
int main(void) { int x = {.x = 1}; return x; }
// ---
// error: incompatible types assigning `int` to `int *`
int main(void) { int *p = {{5}}; return 0; }
// ---
// error: void value not ignored
void f(void);
int main(void) { int x = {f()}; return x; }
// ---
// error: empty initializer braces are a C23 feature
// std: c17
int main(void) { int x = {}; return x; }
// ---
// error: expected '}'
int main(void) { int x = {1 2}; return x; }
// ---
// error: expected '='
int main(void) { int x = {[0] 1}; return x; }
// ---
// tbd: designator ranges are not yet supported (TBD)
int main(void) { int a[4] = {[0 ... 3] = 1}; return a[0]; }
// ---
// tbd: array initializers are not yet supported (TBD)
int main(void) { int a[3] = {1, 2, 3}; return a[0] - 1; }
