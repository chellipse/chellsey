/* A label may prefix any statement (6.8.1): loops, if, switch, empty
   statement, a block, and another label. Jumping to each form must land
   on the whole labelled statement. Successive labels share one target. */
int main(void) {
    int s = 0;
    goto on_loop;
    s = 99;
on_loop:
    for (int i = 0; i < 3; i++) s += 1;   /* s = 3 */
    goto on_if;
    s = 99;
on_if:
    if (1) s += 1; else s = 99;           /* s = 4 */
    goto on_switch;
    s = 99;
on_switch:
    switch (2) { case 2: s += 1; break; default: s = 99; } /* s = 5 */
    goto on_do;
    s = 99;
on_do:
    do s += 1; while (0);                 /* s = 6 */
    goto on_empty;
    s = 99;
on_empty:
    ;
    s += 1;                               /* s = 7 */
    goto second;
first:
second:
    s += 1;                               /* s = 8 */
    /* a label on a block, re-entered by a backward goto, re-runs the
       block's declarations each time */
    int i = 0;
top:
    { int x = 3; s += x; i++; if (i < 2) goto top; } /* +6 -> 14 */
    if (s != 14) return s;
    return 0;
}
