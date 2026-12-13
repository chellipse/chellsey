/* Dangling else binds to the innermost enclosing if (6.8.4.1), including
   when the then-branch is an unbraced loop body or a switch statement.
   Returns 0 only if every binding matches the nearest-if rule. */
int main(void) {
    int s = 0;
    /* else belongs to the inner if: s = 2, not 9 */
    if (1) if (0) s = 9; else s = 2;
    if (s != 2) return 1;
    /* the outer if is false, so its else arm runs despite the inner if */
    if (0) if (1) s = 99; else s = 98; else s += 3; /* s = 5 */
    if (s != 5) return 2;
    /* if as an unbraced for body: else pairs with that if, per iteration */
    for (int i = 0; i < 4; i++)
        if (i < 2) s += 1; else s += 10; /* +1 +1 +10 +10 = 22 -> s = 27 */
    if (s != 27) return 3;
    /* then-branch is a switch; the else still belongs to the if (false) */
    if (0) switch (1) { case 1: s = 99; break; } else s += 1; /* s = 28 */
    if (s != 28) return 4;
    return 0;
}
