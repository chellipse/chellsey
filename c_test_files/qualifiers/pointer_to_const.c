/* Pointer to const int: the pointee is read through it, never written. */
int main(void) { int x = 1; const int *p = &x; return *p; }
