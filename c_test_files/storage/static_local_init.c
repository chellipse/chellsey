/* Valid C23: block-scope static local. gcc -std=c23 -pedantic-errors
   accepts. chellsey rejects with "expected an expression" at `static`
   (storage-class-specifiers not parsed in block declarations). */
int main(void) { static int x = 1; return x; }
