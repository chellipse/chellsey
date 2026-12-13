/* A function receiving stack parameters calls another with a different number
   of stack arguments, chaining 7 -> 9 -> 8 -> 7 parameters. */
int leaf7(int a, int b, int c, int d, int e, int f, int g) {
    return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7;
}

int mid8(int a, int b, int c, int d, int e, int f, int g, int h) {
    int x = leaf7(h, g, f, e, d, c, b + a);
    return x + g * 11 + h * 13;
}

int mid9(int a, int b, int c, int d, int e, int f, int g, int h, int i) {
    int x = mid8(i, h, g, f, e, d, c + a, b + i);
    return x + g * 3 + h * 5 + i * 7;
}

int top7(int a, int b, int c, int d, int e, int f, int g) {
    int x = mid9(a + 1, b + 2, c + 3, d + 4, e + 5, f + 6, g + 7, g * 2 + 1, a + g);
    return x + g * 17;
}

int main(void) {
    int r = top7(2, 5, 3, 7, 1, 4, 9);
    return r % 251;
}
