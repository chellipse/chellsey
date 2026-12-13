/* Const pointer: the pointer object itself is read-only, the pointee is not. */
int main(void) { int x = 1; int * const p = &x; *p = 2; return x; }
