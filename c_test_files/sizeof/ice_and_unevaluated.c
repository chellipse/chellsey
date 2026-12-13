/* `sizeof`/`alignof` in integer constant expressions (array sizes,
   `case` labels; N3220 6.6, 6.5.4.5), 64-bit size computation for huge
   type sizes, and unevaluated operands whose UB must not happen. */
int side_effect(int *p) {
    *p += 1;
    return *p;
}

int main(void) {
    /* Nested dimensions built from `sizeof`/`alignof` of other types. */
    int a[sizeof(char)][sizeof(int)];
    int b[sizeof(int[sizeof(char)])];
    char aligned[alignof(long) * 3];
    int from_expr[sizeof(int) + alignof(short)];
    if (sizeof a != 16) return 1;
    if (sizeof b != 16) return 2;
    if (sizeof aligned != 24) return 3;
    if (sizeof from_expr != 24) return 4;

    /* Huge sizes are computed in 64 bits (type-name only: no object). */
    if (sizeof(int[1000000000]) != 4000000000UL) return 5;
    if (sizeof(long[536870912]) != 4294967296UL) return 6;
    if (sizeof(char[4294967295UL]) != 4294967295UL) return 7;
    if (alignof(char[4294967296UL]) != 1) return 8;

    /* `case` labels from `sizeof` arithmetic, including unsigned wrap
       converted back to `int` for the switch. */
    int hit = 0;
    switch (16) {
        case sizeof(long) * 2: hit = 1; break;
        default: hit = 2; break;
    }
    if (hit != 1) return 9;
    switch (-1) {
        case sizeof(char) - 2: hit = 3; break;
        default: hit = 4; break;
    }
    if (hit != 3) return 10;
    switch (0) {
        case sizeof(int) - sizeof(int): hit = 5; break;
        default: hit = 6; break;
    }
    if (hit != 5) return 11;

    /* Unevaluated operands: calls, increments, assignments, division
       by zero, null dereference, and out-of-range shifts do nothing
       and are not diagnosed. */
    int i = 7;
    if (sizeof(side_effect(&i)) != 4) return 12;
    if (sizeof(i++) != 4) return 13;
    if (sizeof(i = 99) != 4) return 14;
    if (sizeof(1 / 0) != 4) return 15;
    if (sizeof(1 << -1) != 4) return 16;
    if (sizeof(1 << 100) != 4) return 17;
    if (sizeof(*(int *)0) != 4) return 18;
    if (sizeof(sizeof(int) / 0) != 8) return 19;
    if (i != 7) return 20;

    /* The same holds when the operand feeds an array bound. */
    int dyn[sizeof(i++)];
    int dz[sizeof(1 / 0)];
    if (sizeof dyn != 16 || sizeof dz != 16) return 21;
    if (i != 7) return 22;
    return 0;
}
