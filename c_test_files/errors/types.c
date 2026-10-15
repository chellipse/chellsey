// error: incompatible types assigning `long long *` to `long *`
int main(void) { long long x = 0; long *p = &x; return 0; }
// ---
// error: incompatible types assigning `long *` to `long long *`
int main(void) { long x = 0; long long *p = &x; return 0; }
// ---
// error: incompatible types assigning `char *` to `signed char *`
int main(void) { char c = 0; signed char *p = &c; return 0; }
// ---
// error: incompatible types assigning `unsigned char *` to `char *`
int main(void) { unsigned char c = 0; char *p = &c; return 0; }
// ---
// error: comparison of incompatible types `long *` and `long long *`
int main(void) { long a = 0; long long b = 0; return &a == &b; }
// ---
// error: conflicting declaration of `f`
long f(void);
long long f(void);
int main(void) { return 0; }
// ---
// error: conflicting declaration of `g`
void g(char c);
void g(signed char c);
int main(void) { return 0; }
// ---
// tbd: integer constant is too large for `long long`
int main(void) { return 18446744073709551615 != 0; }
