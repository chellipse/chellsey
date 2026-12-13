/* Valid C23: nullptr constant assigned to a pointer. gcc
   -std=c23 -pedantic-errors accepts. chellsey rejects with
   "`nullptr` is not yet supported (TBD)". */
int main(void) { int *p = nullptr; return p == 0; }
