/* Top-level qualifiers on parameters do not affect function type
   compatibility (6.7.7.4p14), while qualified pointees must match. */
void f(int);
void f(const int x) { }
int g(const int *);
int g(const int *p) { return *p; }
int main(void) {
    int x = 5;
    f(x);
    return g(&x);
}
