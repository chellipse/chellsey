/* Seven, eight, and nine integer parameters with position-dependent weights. */
int f7(int a, int b, int c, int d, int e, int f, int g) {
    return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7;
}

int f8(int a, int b, int c, int d, int e, int f, int g, int h) {
    return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8;
}

int f9(int a, int b, int c, int d, int e, int f, int g, int h, int i) {
    return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8 + i * 9;
}

int main(void) {
    int r7 = f7(1, 2, 3, 4, 5, 6, 7);
    int r8 = f8(2, 3, 5, 7, 11, 13, 17, 19);
    int r9 = f9(3, 1, 4, 1, 5, 9, 2, 6, 5);
    return (r7 * 3 + r8 * 5 + r9 * 7) % 251;
}
