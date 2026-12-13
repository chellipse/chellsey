/* Nested calls whose register and stack arguments are themselves calls with
   stack arguments, exercising outgoing-area reuse without clobbering earlier
   evaluated arguments. */
int w7(int a, int b, int c, int d, int e, int f, int g) {
    return (a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7) % 97;
}

int w8(int a, int b, int c, int d, int e, int f, int g, int h) {
    return (a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8) % 101;
}

int w9(int a, int b, int c, int d, int e, int f, int g, int h, int i) {
    return (a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8 + i * 9) % 251;
}

int main(void) {
    return w9(
        w7(1, 2, 3, 4, 5, 6, 7),
        w8(2, 3, 4, 5, 6, 7, 8, 9),
        3,
        w7(7, 6, 5, 4, 3, 2, 1),
        5,
        6,
        w7(10, 20, 30, 40, 50, 60, 70),
        w8(9, 8, 7, 6, 5, 4, 3, 2),
        w9(1, 3, 5, 7, 9, 11, 13, 15, 17)
    );
}
