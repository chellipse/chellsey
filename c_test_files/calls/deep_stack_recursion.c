/* Recursion through stack arguments at depth: a 9-parameter function
   rotating its arguments 500 deep, and mutual recursion through
   8-parameter functions 1000 deep. Frame layout for incoming stack
   parameters must survive arbitrary nesting. */
long rec9(int depth, int a, int b, int c, int d, int e, int f, int g,
          int h) {
    if (depth == 0) return (long)a + b + c + d + e + f + g + h;
    return rec9(depth - 1, b, c, d, e, f, g, h, a) + depth;
}

int even8(int n, int a, int b, int c, int d, int e, int f, int g);
int odd8(int n, int a, int b, int c, int d, int e, int f, int g) {
    if (n == 0) return a;
    return even8(n - 1, b, c, d, e, f, g, a);
}

int even8(int n, int a, int b, int c, int d, int e, int f, int g) {
    if (n == 0) return a;
    return odd8(n - 1, b, c, d, e, f, g, a);
}

int main(void) {
    long r = rec9(500, 1, 2, 3, 4, 5, 6, 7, 8);
    long expect = 36;
    for (int i = 1; i <= 500; i++)
        expect += i;
    if (r != expect) return 1;
    if (even8(1000, 42, 0, 0, 0, 0, 0, 0) != 42) return 2;
    if (odd8(999, 42, 0, 0, 0, 0, 0, 0) != 42) return 3;
    return 42;
}
