/* Valid C23: const pointer (pointer object itself const, pointee mutable).
   gcc -std=c23 -pedantic-errors accepts. chellsey rejects with
   "expected an identifier" at `const` after `*` (declarator qualifiers
   not parsed). */
int main(void) { int x = 1; int * const p = &x; *p = 2; return x; }
