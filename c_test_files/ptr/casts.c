// ME-8 batch 4: casts to pointer types (6.5.4). Pointer to pointer
// reinterprets the same address — a character-type view of any object is
// valid (6.5p7), and stepping goes by the new pointee; integer to pointer
// and back round-trips; a narrower integer target keeps the pointer's low
// bits. Returns 0.

int sum_bytes(void *p, int n) {
    unsigned char *b = p;
    int s = 0;
    for (int i = 0; i < n; i++)
        s += b[i];
    return s;
}

int main(void) {
    // a byte view of an int, read and written (x86-64 is little-endian)
    int x = 0x11223344;
    unsigned char *b = (unsigned char *)&x;
    if (b[0] != 0x44 || b[3] != 0x11) return 1;
    b[3] = 0x55;
    if (x != 0x55223344) return 2;
    if (sum_bytes(&x, 4) != 0x44 + 0x33 + 0x22 + 0x55) return 3;

    // plain `char` is signed here: the byte view sign-extends
    int m = -1;
    if (((char *)&m)[2] != -1) return 4;
    if (((unsigned char *)&m)[2] != 255) return 5;

    // a non-character view needs storage of that type (6.5p7): real `short`s,
    // round-tripped through `void *`, and their bytes
    short hs[2];
    hs[0] = 0x3344;
    hs[1] = 0x5522;
    short *halves = (short *)(void *)hs;
    if (halves[1] != 0x5522) return 6;
    if (((unsigned char *)halves)[2] != 0x22) return 24;

    // stepping follows the cast pointer's element type
    int arr[4];
    arr[0] = 10;
    arr[1] = 20;
    arr[2] = 30;
    arr[3] = 40;
    char *c = (char *)arr;
    int *third = (int *)(c + 2 * 4);
    if (*third != 30) return 7;
    if ((char *)(arr + 3) - c != 12) return 8;
    if ((int *)c != arr) return 9;
    long dist = (long)&arr[3] - (long)arr;
    if (dist != 12) return 10;

    // integer <-> pointer round trips
    long addr = (long)&x;
    int *px = (int *)addr;
    if (*px != 0x55223344) return 11;
    unsigned long uaddr = (unsigned long)(void *)px;
    if ((int *)uaddr != &x) return 12;

    // an int converts to a pointer by value: -1 sign-extends, and an
    // unsigned int zero-extends
    if ((long)(void *)-1 != -1) return 13;
    if ((unsigned long)(char *)4294967295u != 4294967295u) return 14;
    if ((unsigned long)(void *)(int)-2 != -2ul) return 15;

    // narrower integer targets keep the low bits; `bool` tests for null
    void *big = (void *)0x1234567ffL;
    if ((unsigned char)big != 0xff) return 16;
    if ((int)big != 0x234567ff) return 17;
    if ((short)(long)(void *)0x18001L != -32767) return 18;
    if ((bool)(int *)0) return 19;
    if (!(bool)px) return 20;
    bool nonnull = (char *)&m;
    if (nonnull != 1) return 21;

    // a cast to a non-void pointer type yields a pointer, not a null
    // pointer constant, but it still converts to the same type
    int *z = (int *)0;
    if (z) return 22;
    void *vz = (char *)0;
    if (vz != 0) return 23;

    return 0;
}
