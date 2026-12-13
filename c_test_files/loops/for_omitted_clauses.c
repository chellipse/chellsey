/* Every for clause may be omitted (6.8.5.3): empty init reuses an outer
   variable, an absent condition is true, an absent step runs nothing, and
   `continue` in a clause-less for jumps to the (absent) condition test. */
int main(void) {
    int s = 0;
    /* omitted init and step; counter driven by the body */
    for (int i = 0; i < 3; ) { s += i; i++; } /* 0+1+2 */
    if (s != 3) return 1;
    /* omitted condition: only the break inside ends the loop */
    int n = 0;
    for (;;) { n++; if (n == 4) break; s += 10; } /* +30 -> 33 */
    if (s != 33) return 2;
    /* omitted step with continue: continue must not skip any step bookkeeping
       (there is none beyond the condition re-test) */
    int i = 0;
    for (; i < 5; ) { i++; if (i % 2) continue; s += 1; } /* i=2,4 -> +2 = 35 */
    if (s != 35) return 3;
    /* empty body and clause-scoped declaration dying at loop end */
    int last = 0;
    for (int j = 0; j < 4; j++); 
    for (int j = 0; j < 4; j++) last = j;
    if (last != 3) return 4;
    return 0;
}
