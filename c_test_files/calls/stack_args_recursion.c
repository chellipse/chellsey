/* Recursion carrying and rotating state through stack arguments. */
int rec9(int depth, int a, int b, int c, int d, int e, int s1, int s2, int s3) {
    if (depth == 0) {
        return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + s1 * 7 + s2 * 11 + s3 * 13;
    }
    int sub = rec9(depth - 1, b, c, d, e, s1, s2 + depth, s3 + a, s1 + 1);
    return (sub + s1 * 3 + s2 * 5 + s3 * 7) % 10000;
}

int main(void) {
    int r = rec9(6, 1, 2, 3, 4, 5, 6, 7, 8);
    return r % 251;
}
