/* Valid C23: restrict-qualified pointer parameter. gcc
   -std=c23 -pedantic-errors accepts. chellsey rejects with
   "expected ')'" at `restrict` (declarator qualifiers not parsed). */
int f(int *restrict p) { return *p; }
int main(void) { int x = 1; return f(&x); }
