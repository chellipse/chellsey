/* Valid C23: pointer to const int. gcc -std=c23 -pedantic-errors accepts.
   chellsey rejects with "expected an expression" at `const` (qualifiers in
   declaration-specifiers are not parsed). Observed 2026 probe run. */
int main(void) { int x = 1; const int *p = &x; return *p; }
