/* Valid C23: register parameter. gcc -std=c23 -pedantic-errors accepts.
   chellsey rejects with "expected a type specifier" at `register`
   (storage-class-specifiers not parsed in parameter declarations). */
int f(register int x) { return x; }
int main(void) { return f(1); }
