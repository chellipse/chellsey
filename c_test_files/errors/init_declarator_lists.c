// error: redeclaration of `a`
int main(void) { int a = 1, a = 2; return a; }
// ---
// error: declaration must declare an identifier
int main(void) { int; return 0; }
// ---
// error: redeclaration of `i`
int main(void) { for (int i = 0, i = 1;;) {} }
