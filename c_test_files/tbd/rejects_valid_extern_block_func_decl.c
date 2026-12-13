/* Valid C23: block-scope extern function declaration. gcc
   -std=c23 -pedantic-errors accepts. chellsey rejects with "expected an
   expression" at `extern` (storage-class-specifiers not parsed). */
int f(void) { return 1; }
int main(void) { extern int f(void); return f(); }
