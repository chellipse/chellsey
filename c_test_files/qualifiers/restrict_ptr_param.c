/* Restrict-qualified pointer parameter to an object type. */
int f(int *restrict p) { return *p; }
int main(void) { int x = 1; return f(&x); }
