/* Valid C23: const-qualified int object. gcc -std=c23 -pedantic-errors
   accepts. chellsey rejects with "expected an expression" at `const`
   (qualifiers not parsed). Same root cause as pointer-to-const. */
int main(void) { const int x = 1; return x; }
