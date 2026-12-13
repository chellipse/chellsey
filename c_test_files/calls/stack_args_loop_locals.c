/* Stack-argument calls inside a loop with many mixed-alignment locals so
   frame overlap or stack alignment bugs show across iterations. */
int step7(int a, int b, int c, int d, int e, int f, int g) {
    return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7;
}

int step8(int a, int b, int c, int d, int e, int f, int g, int *p) {
    *p += g;
    return a * 1 + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7;
}

int step9(int a, int b, int c, int d, int e, int f, signed char g, short h, int i) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + (int)g * 7 + (int)h * 8 + i * 9;
}

int main(void) {
    signed char c1 = -3;
    char buf[13];
    short s1 = -11;
    int arr[5];
    long l1 = 100;
    long l2 = -200;
    int acc = 17;

    for (int i = 0; i < 13; ++i) buf[i] = (char)(i * 2 - 5);
    for (int i = 0; i < 5; ++i) arr[i] = i * 3 + 1;

    for (int i = 0; i < 5; ++i) {
        int r7 = step7(i, arr[i], (int)buf[i], (int)c1, (int)s1, acc % 29, i + 7);
        int r8 = step8(i + 1, arr[4 - i], (int)buf[i + 5], (int)l1 % 31, (int)l2 % 23, r7 % 41, i * 2 + 3, &acc);
        int r9 = step9(1, 2, 3, 4, 5, 6, (signed char)(c1 - i), (short)(s1 - i * 3), r8 % 53);
        arr[i] = (arr[i] + r7 + r8 + r9) % 199;
        l1 += arr[i];
        l2 -= r7 % 17;
    }

    long total = l1 + l2 + (long)acc * 3 + (long)arr[0] * 5 + (long)arr[4] * 7 + (long)buf[12] * 11;
    long m = total % 251;
    if (m < 0) m += 251;
    return (int)m;
}
