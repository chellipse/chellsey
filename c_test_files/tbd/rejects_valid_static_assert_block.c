/* Valid C23: block-scope _Static_assert with a true constant. gcc
   -std=c23 -pedantic-errors accepts. chellsey rejects with
   "expected an expression" at `_Static_assert` (not parsed as a
   declaration). */
int main(void) { _Static_assert(1, "ok"); return 0; }
