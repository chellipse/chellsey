/* `register` parameters (N3220 6.7.2): only `register` is allowed on a
   parameter, in any position among the specifiers, named or not. */
int add(register int a, register int b) { return a + b; }
int neg(int register x) { return -x; }
const int *first(const register int *p) { return p; }

int main(void) {
    int x = 5;
    return add(neg(40), *first(&x)) + (first(&x) != &x); /* 7 */
}
