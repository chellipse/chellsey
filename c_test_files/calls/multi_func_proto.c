/* File-scope declarations share the declaration-specifier + init-declarator
   list grammar (N3220 6.7.1, 6.9), so one declaration may introduce multiple
   function prototypes with distinct derived return types. */
int f(void), g(int x), *h(int *p);
int f(void) { return 10; }
int g(int x) { return x + 1; }
int *h(int *p) { return p; }
int main(void) {
    int v = 5;
    return f() + g(*h(&v));
}
