/* Valid C23: volatile-qualified int. gcc -std=c23 -pedantic-errors accepts.
   chellsey rejects with "expected an expression" at `volatile`
   (qualifiers not parsed). */
int main(void) { volatile int x = 1; x = 2; return x; }
