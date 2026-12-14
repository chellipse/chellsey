/* A block-scope compound literal has automatic storage duration: its
   initializer is evaluated each time control reaches it, and the object
   is a fresh one at each occurrence (N3220 6.5.2.5p6). */
int n;

int bump(void) {
    return ++n;
}

int main(void) {
    int fails = 0;

    /* the initializer re-runs in a loop, with non-constant expressions */
    int sum = 0;
    for (int i = 0; i < 3; i++) {
        sum += ((int[]){bump()})[0];
        int *p = &(int[]){i * 10}[0];
        sum += *p;
    }
    if (sum != 1 + 2 + 3 + 0 + 10 + 20 || n != 3) fails += 1;

    /* an unselected conditional arm is not evaluated */
    int y = 1 ? 2 : ((int[]){bump()})[0];
    if (y != 2 || n != 3) fails += 2;
    int z = 0 ? ((int[]){bump()})[0] : 7;
    if (z != 7 || n != 3) fails += 4;

    /* comma and conditional expressions inside and around literals */
    if ((0, (int){11}) != 11) fails += 8;
    int *p = (0, (int[]){5, 6});
    if (p[1] != 6) fails += 16;

    /* _Generic: the controlling literal decays like any array, an
       unselected association's literal is not evaluated */
    if (_Generic((int[]){1, 2}, int *: 5, default: 6) != 5) fails += 32;
    if (_Generic((int){1}, int: 7, default: 8) != 7) fails += 64;
    if (_Generic(1, int: (int){9}, default: (int){bump()}) != 9) fails += 128;
    if (n != 3) fails += 256;

    /* sizeof does not evaluate the initializer */
    if (sizeof (int[]){bump(), bump()} != 2 * sizeof(int)) fails += 512;
    if (n != 3) fails += 1024;

    /* prefix and postfix updates on a scalar literal */
    if (++(int){5} != 6) fails += 4096;
    if ((int){5}++ != 5) fails += 8192;
    if ((int){5}-- != 5) fails += 16384;
    (int[]){1, 2}[0]++;
    if ((int[]){1, 2}[0]++ != 1) fails += 32768;

    /* mutation within one iteration does not leak into the next */
    for (int i = 0; i < 2; i++) {
        int *a = (int[]){3};
        if (a[0] != 3) fails += 2048;
        a[0] = 99;
    }

    return fails == 0 ? 0 : 1;
}
