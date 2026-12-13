/* `auto` and `register` block-scope objects (N3220 6.7.2): specifier order
   is free, and both behave as ordinary automatic objects. */
int main(void) {
    auto int a = 20;
    register int b = 20;
    int register c = 1;
    const register int d = 1;
    register long e = 0;
    auto int *p = &a;
    for (register int i = 0; i < 3; i++) {
        e += i;
    }
    *p += c;
    return a + b + d + (int)e; /* 21 + 20 + 1 + 3 = 45 */
}
