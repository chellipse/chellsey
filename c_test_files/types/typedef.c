typedef int T;
typedef long L;
typedef T *TP;
typedef const T *TCP;
typedef int A3[3];
typedef unsigned char Byte;

int main(void) {
    T x = 40;
    if (x + 2 != 42) return 1;
    L big = x;
    if (sizeof(big) != 8) return 2;
    TP p = &x;
    *p = 41;
    if (x != 41) return 3;
    // a qualifier on a pointer typedef qualifies the pointer itself
    const TP cp = p;
    if (*cp != 41) return 4;
    TCP tcp = p;
    if (*tcp != 41) return 5;
    // qualifiers accumulate across typedef layers without stacking
    typedef const T CT;
    typedef CT CCT;
    const CCT cx = 3;
    if (cx != 3) return 11;
    A3 a;
    a[0] = 1;
    a[1] = 0;
    a[2] = 3;
    if (a[0] + a[1] + a[2] != 4) return 6;
    Byte b = 200;
    if (b != 200) return 7;
    // casts and sizeof over typedef names, with declarators of their own
    if (sizeof(T) != 4 || sizeof(TP) != 8 || sizeof(A3) != 12) return 8;
    if ((T)big != 41) return 9;
    L *lp = (L *)&x;
    (void)lp;
    // a typedef chained through other typedefs, several declarators at once
    typedef T Pair[2];
    Pair pair;
    pair[0] = 10;
    pair[1] = 20;
    if (pair[0] + pair[1] != 30) return 10;
    // attributes in every position around a typedef name, C23 and GNU
    [[maybe_unused]] typedef int AT [[maybe_unused]];
    typedef long ALT __attribute__((unused));
    [[maybe_unused]] AT av = 5;
    AT __attribute__((unused)) aw = 6;
    __attribute__((unused)) AT ax = 7;
    if (av + aw + ax != 18) return 12;
    if (sizeof(__attribute__((unused)) ALT) != 8) return 13;
    if ((__attribute__((unused)) T)big != 41) return 14;
    if ((T)big != (__attribute__((unused)) T)big) return 15;
    return x - 41 + (int)b - 200;
}
