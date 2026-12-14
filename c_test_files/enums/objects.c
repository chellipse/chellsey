enum E { A = 42 };
enum F { P = 5, Q = 6 };
int add(enum F e) { return e + Q; }
enum F get(void) { return Q; }
// An enumeration defined in a definition's parameter list has its
// enumerators in the body's outermost scope.
int shift(enum N { N1 = 3 } e) { return e + N1; }
int total(enum E a[3]) { return a[2] + sizeof(a); }
int main(void) {
    enum E x = A;
    enum E *p = &x;
    if (*p != 42) return 1;
    enum E arr[3];
    arr[2] = A + 2;
    if (total(arr) != 44 + 8) return 2;
    p = arr;
    p++;
    *p = A + 1;
    if (arr[1] != 43) return 3;
    if (add(P) != 11 || get() != 6) return 4;
    int sizes[Q];
    sizes[5] = 9;
    if (sizes[5] != 9) return 5;
    _Static_assert(Q == 6, "q");
    _Static_assert(sizeof(enum E) == 4, "size");
    switch (x) {
        case A: break;
        default: return 6;
    }
    enum F f = (enum F)7;
    if (f != 7) return 7;
    const enum E cx = A;
    const enum E *cp = &x;
    if (*cp != 42 || cx != 42) return 8;
    if ((char)A != 42) return 9;
    enum E *vp = (enum E *)&x;
    if (*vp != 42) return 10;
    // Every declarator in a list shares the one enumeration.
    enum M { M1 = 2 } m = M1, *mp = &m;
    if (*mp != 2 || m != 2) return 11;
    if (shift(3) != 6) return 12;
    return 0;
}
