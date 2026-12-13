/* Array non-decay, parameter adjustment, unevaluated operands, and integer
   constant expressions with `sizeof` and `alignof` (N3220 6.3.2.1, 6.5.4.5, 6.6). */
int side_effect(int *p) {
    *p = *p + 100;
    return *p;
}

int param_array_1d(int p[3]) {
    return sizeof p == sizeof(int *) && sizeof *p == sizeof(int);
}

int param_array_2d(int p[2][3]) {
    return sizeof p == sizeof(int (*)[3]) && sizeof *p == 12 && sizeof p[0] == 12;
}

int param_sizeof_bound(int n, int a[sizeof n]) {
    return sizeof a == sizeof(int *) && n == 5;
}

int main(void) {
    /* Arrays do not decay as direct operands of `sizeof`. */
    int a[3];
    int b[3];
    int m[2][3];
    if (sizeof a != 12) return 1;
    if (sizeof(a) != 12) return 2;
    if (sizeof((a)) != 12) return 3;
    if (sizeof &a != 8) return 4;
    if (sizeof *&a != 12) return 5;
    if (sizeof *a != 4) return 6;
    if (sizeof a[0] != 4) return 7;
    if (sizeof(a + 0) != 8) return 8;
    if (sizeof(0, a) != 8) return 9;
    if (sizeof(1 ? a : b) != 8) return 10;

    if (sizeof m != 24) return 11;
    if (sizeof m[0] != 12) return 12;
    if (sizeof *m != 12) return 13;
    if (sizeof m[0][0] != 4) return 14;
    if (sizeof **m != 4) return 15;

    /* Array-typed parameters adjust to pointers. */
    if (!param_array_1d(a)) return 16;
    if (!param_array_2d(m)) return 17;
    if (!param_sizeof_bound(5, a)) return 18;

    /* Operand is not evaluated: side effects and UB do not happen. */
    int i = 7;
    if (sizeof(i++) != 4) return 19;
    if (sizeof(++i) != 4) return 20;
    if (sizeof(i = 99) != 4) return 21;
    if (sizeof(i += 10) != 4) return 22;
    if (sizeof(side_effect(&i)) != 4) return 23;
    if (sizeof(*(int *)0) != 4) return 24;
    if (sizeof(1 / 0) != 4) return 25;
    if (i != 7) return 26;

    /* Integer constant expressions: array bounds, `case` labels, NPCs. */
    int dyn[sizeof(int) * 2];
    if (sizeof dyn != 32) return 27;
    char aligned[alignof(long) * 3];
    if (sizeof aligned != 24) return 28;
    int from_uneval[sizeof(i++)];
    if (sizeof from_uneval != 16 || i != 7) return 29;
    int *np = sizeof(int) - sizeof(int);
    if (np != 0) return 30;

    int hit = 0;
    switch (8) {
        case sizeof(char): hit = 1; break;
        case sizeof(int): hit = 2; break;
        case alignof(long): hit = 3; break;
        default: hit = 4; break;
    }
    if (hit != 3) return 31;

    switch (12) {
        case sizeof a: hit = 10; break;
        default: hit = 11; break;
    }
    if (hit != 10) return 32;

    return 0;
}
