// `sizeof` does not evaluate its operand (6.5.3.4p1): side effects in a
// `sizeof` operand must not happen, and `sizeof` without parentheses
// still takes a unary expression. Array and pointer-to-array operands
// keep their undecyayed types. Returns 42.

int main(void) {
    int a[4];
    a[0] = 10; a[1] = 20; a[2] = 30; a[3] = 40;
    int m[2][3];

    if (sizeof a != 16) return 1;
    if (sizeof m != 24) return 2;
    if (sizeof m[0] != 12) return 3;

    int i = 1;
    if (sizeof(a[i++]) != 4) return 4;
    if (i != 1) return 5;

    int *p = a;
    if (sizeof *p != 4) return 6;
    if (sizeof(*p++) != 4) return 7;
    if (p != a) return 8;

    int (*q)[4] = &a;
    if (sizeof *q != 16) return 9;
    if (sizeof(q++) != 8) return 10;
    if (q != &a) return 11;
    if (sizeof(q[0]) != 16) return 12;
    if (sizeof(q[0][0]) != 4) return 13;

    if (sizeof(++a[0]) != 4) return 14;
    if (a[0] != 10) return 15;

    return 42;
}
