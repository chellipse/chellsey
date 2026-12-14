/* A scalar's initializer may be wrapped in braces (N3220 6.7.10p11); C23's
   empty `= {}` zero-initializes it. Each converts as assignment does. */
int bump(int *n) {
    return ++*n;
}

int main(void) {
    int x = {3};
    int *p = {0};
    int z = {};
    int *q = {};
    long l = {-5};
    unsigned char c = {300 - 235};
    _Bool b = {7};
    int *r = {&x};
    if (x != 3 || p || z != 0 || q || l != -5 || c != 65 || b != 1 || *r != 3)
        return 1;

    // the braced expression is evaluated exactly once
    int n = 0;
    int y = {bump(&n) * 10};
    if (n != 1 || y != 10)
        return 2;

    // a braced initializer in a `for` declaration
    int sum = 0;
    for (int i = {0}, lim = {4}; i < lim; i++)
        sum += i;
    return sum + x;
}
