/* Compound literals (N3220 6.5.2.5): scalar and array types, an array
   bound inferred from the initializer, subscript and postfix operators
   on the literal, array decay, and assignment through the literal. */
int inc(int x) {
    return x + 1;
}

int main(void) {
    int fails = 0;

    if ((int){5} != 5) fails += 1;
    (int){1} = 4;
    if ((long){3} + (int){2} != 5) fails += 2;

    if ((int[]){1, 2, 3}[2] != 3) fails += 4;
    if (sizeof (int[]){1, 2, 3} != 3 * sizeof(int)) fails += 8;
    if (sizeof (int[2]){1, 2} != 2 * sizeof(int)) fails += 16;

    int *p = (int[]){4, 5, 6};
    if (p[0] != 4 || p[1] != 5 || p[2] != 6) fails += 32;
    p[1] = 50;
    if (p[1] != 50) fails += 64;

    (int[]){1, 2}[0] = 9;
    int *q = &(int[]){1, 2}[1];
    *q = 8;
    if (*q != 8) fails += 128;

    int (*rows)[2] = (int[][2]){1, 2, 3, 4};
    if (rows[1][0] != 3) fails += 256;

    char *s = (char[]){"abc"};
    if (s[0] != 'a' || s[2] != 'c' || s[3] != 0) fails += 512;
    if (sizeof (char[]){"abc"} != 4) fails += 1024;
    if (sizeof (char[3]){"abc"} != 3) fails += 2048;

    const int *cp = (const int[]){7, 8};
    if (cp[0] != 7 || cp[1] != 8) fails += 4096;

    int (*fp)(int) = (int (*)(int)){inc};
    if (fp(2) != 3) fails += 8192;
    if (((int (*)(int)){inc})(4) != 5) fails += 16384;

    return fails == 0 ? 0 : 1;
}
