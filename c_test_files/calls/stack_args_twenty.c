/* Twenty integer parameters: six in registers, fourteen on the stack,
   each weighted by its position so any slot permutation or overwrite
   among stack arguments changes the result. */
long f20(int a, int b, int c, int d, int e, int f, int g, int h, int i,
         int j, int k, int l, int m, int n, int o, int p, int q, int r,
         int s, int t) {
    return (long)a * 1 + (long)b * 2 + (long)c * 3 + (long)d * 4
         + (long)e * 5 + (long)f * 6 + (long)g * 7 + (long)h * 8
         + (long)i * 9 + (long)j * 10 + (long)k * 11 + (long)l * 12
         + (long)m * 13 + (long)n * 14 + (long)o * 15 + (long)p * 16
         + (long)q * 17 + (long)r * 18 + (long)s * 19 + (long)t * 20;
}

int main(void) {
    long v = f20(1, 2, 3, 4, 5, 6, 7, 8, 9, 10,
                 11, 12, 13, 14, 15, 16, 17, 18, 19, 20);
    long m = v % 251;
    return (int)m;
}
