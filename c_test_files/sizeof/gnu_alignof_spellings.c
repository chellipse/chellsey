/* GNU spellings `__alignof__` / `__alignof` of `_Alignof` (gcc accepts
   them in every language mode), usable in constant expressions. */
int a1[__alignof__(int)];
int a2[__alignof(int)];

int main(void) {
    if (sizeof a1 != 4) return 1;
    if (sizeof a2 != 4) return 2;
    if (__alignof__(long) != _Alignof(long)) return 3;
    if (__alignof(double) != _Alignof(double)) return 4;
    if (__alignof__(char[32]) != 1) return 5;
    if (sizeof __alignof__(int) != sizeof(unsigned long)) return 6;
    return 0;
}
