/* `sizeof` and `alignof`/`_Alignof` on type names (N3220 6.5.4.5):
   integer types including `_Bool`/`bool`, pointers, arrays, and `size_t`
   (`unsigned long`) result typing. */
int main(void) {
    if (sizeof(_Bool) != 1) return 1;
    if (sizeof(bool) != 1) return 2;
    if (sizeof(char) != 1) return 3;
    if (sizeof(signed char) != 1) return 4;
    if (sizeof(unsigned char) != 1) return 5;
    if (sizeof(short) != 2) return 6;
    if (sizeof(unsigned short) != 2) return 7;
    if (sizeof(int) != 4) return 8;
    if (sizeof(unsigned int) != 4) return 9;
    if (sizeof(long) != 8) return 10;
    if (sizeof(unsigned long) != 8) return 11;
    if (sizeof(long long) != 8) return 12;
    if (sizeof(unsigned long long) != 8) return 13;

    if (sizeof(void *) != 8) return 14;
    if (sizeof(char *) != 8) return 15;
    if (sizeof(int *) != 8) return 16;
    if (sizeof(int **) != 8) return 17;
    if (sizeof(int (*)[3]) != 8) return 18;
    if (sizeof(int (*)[]) != 8) return 19;

    if (sizeof(char[5]) != 5) return 20;
    if (sizeof(int[3]) != 12) return 21;
    if (sizeof(int[2][3]) != 24) return 22;
    if (sizeof(long[4]) != 32) return 23;
    if (sizeof(int[sizeof(int)]) != 16) return 24;

    if (alignof(_Bool) != 1) return 25;
    if (_Alignof(bool) != 1) return 26;
    if (alignof(char) != 1) return 27;
    if (alignof(short) != 2) return 28;
    if (_Alignof(int) != 4) return 29;
    if (alignof(long) != 8) return 30;
    if (alignof(long long) != 8) return 31;
    if (alignof(void *) != 8) return 32;
    if (alignof(int (*)[]) != 8) return 33;
    /* Array type alignment is its element's alignment, even for 16+ byte arrays. */
    if (alignof(char[16]) != 1) return 34;
    if (alignof(int[10]) != 4) return 35;

    /* Result type is `size_t` (`unsigned long` on LP64). */
    if (!(sizeof(int) - 5 > 0)) return 36;
    if (!(alignof(int) - 5 > 0)) return 37;
    if (sizeof(sizeof(int)) != 8) return 38;
    if (sizeof(alignof(int)) != 8) return 39;
    if (sizeof(sizeof(char) + 1) != 8) return 40;
    return 0;
}
