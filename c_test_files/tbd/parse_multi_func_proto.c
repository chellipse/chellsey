/* File-scope declarations may declare multiple function prototypes separated by
   commas (N3220 6.7p1, 6.9p1). gcc accepts and returns 16; chellsey rejects
   with `expected ';'`. */
int f(void), g(int x);
int f(void) { return 10; }
int g(int x) { return x + 1; }
int main(void) { return f() + g(5); }
