// error: expected ')'
int f(int, ..., int);
int main(void) { return 0; }
// ---
// error: takes at least 1 argument(s), but 0 given
int f(int n, ...);
int main(void) { return f(); }
// ---
// error: conflicting declaration of `f`
int f(int);
int f(int, ...);
int main(void) { return 0; }
// ---
// error: conflicting declaration of `f`
int f(...);
int f(int);
int main(void) { return 0; }
// ---
// error: void value not ignored as it ought to be
void g(void);
int f(int n, ...);
int main(void) { return f(1, g()); }
// ---
// error: incompatible types assigning
int f(int *p, ...);
int main(void) { return f(1.0, 2); }
