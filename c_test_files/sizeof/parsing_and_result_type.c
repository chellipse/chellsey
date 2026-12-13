/* Parse disambiguation of `sizeof` (N3220 6.5.4.5) and the `size_t`
   (unsigned long) result type in arithmetic, comparison, ternary,
   and shift expressions. */
int main(void) {
    /* `sizeof(type)` binds tighter than `*`: (sizeof(int)) * (*p), not
       sizeof((int)*p). */
    int a[2];
    a[0] = 3;
    int *p = a;
    if (sizeof(int) * *p != 12) return 1;
    if (sizeof (int) * *p != 12) return 2;

    /* `sizeof unary-expression`: `-`, `+`, `!`, `~`, `*`, postfix `++`. */
    char c = 1;
    if (sizeof -c != 4) return 3;
    if (sizeof +c != 4) return 4;
    if (sizeof !c != 4) return 5;
    if (sizeof ~c != 4) return 6;
    if (sizeof *p++ != 4) return 7;
    if (p != a) return 8; /* operand is unevaluated */

    /* Nested `sizeof` and `alignof` as operands. */
    if (sizeof sizeof c != 8) return 9;
    if (sizeof alignof(int) != 8) return 10;
    if (sizeof(_Alignof(int)) != 8) return 11;
    if (sizeof(int) + alignof(long) != 12) return 12;

    /* Result is unsigned: comparisons and subtraction wrap unsigned. */
    if ((-1 < sizeof(int)) != 0) return 13;
    if ((-1L < sizeof(int)) != 0) return 14;
    if (!(sizeof(int) - 8 > 0)) return 15;
    if (sizeof(int) - 8 != (unsigned long)-4) return 16;
    if (!(alignof(int) - 5 > 0)) return 17;

    /* Usual arithmetic conversions with `sizeof`: ternary picks the
       unsigned long type, so -1 converts to a huge unsigned value. */
    if ((1 ? -1 : sizeof(int)) != (unsigned long)-1) return 18;
    if ((0 ? -1 : sizeof(int)) != 4) return 19;

    /* Shifts by a plain `sizeof` count, and of a `sizeof` result. */
    if ((1 << sizeof(char)) != 2) return 20;
    if ((sizeof(int) << 1) != 8) return 21;
    if ((sizeof(long) >> sizeof(char)) != 4) return 22;
    if (sizeof(1 << sizeof(char)) != 4) return 23;

    /* Casts apply to the `sizeof` result, and vice versa. */
    if ((int)sizeof(long) * 2 != 16) return 24;
    if (sizeof((char)sizeof(long)) != 1) return 25;
    if (sizeof((int)1) != 4) return 26;

    /* `sizeof` in an index, loop bound, and controlling expressions. */
    int arr[10];
    arr[sizeof(int) - 1] = 7;
    if (arr[3] != 7) return 27;
    int sum = 0;
    for (int i = 0; i < sizeof arr / sizeof *arr; i++) sum += i;
    if (sum != 45) return 28;
    return 0;
}
