/* Case labels may sit inside nested statements of the switch body
   (6.8.4.2): dispatch jumps straight into a loop body, bypassing its
   controlling expression and any skipped declarations, and looping then
   resumes through the conditions as usual (Duff's device). Variables
   jumped over are only ever assigned before being read. */
int f(int n) {
    int s = 0;
    int i = 10; /* while condition false on entry... */
    switch (n) {
        case 1:
            while (i < 2) { /* ...but case 2 below jumps into the body */
            case 2:
                s += 5;
                i = 2; /* assigned, so the condition test after the body exits */
            }
            s += 1;
            break;
        default:
            s = 99;
    }
    return s;
}
int g(int n) {
    int s = 0;
    int i = 0;
    switch (n) {
        case 3:
            s += 30;
            /* fallthrough into the do-while from above */
        case 2:
            do {
                s += 2;
                i++;
            case 4:
                s += 40;
                i++;
            } while (i < 2);
            break;
        default:
            s = 99;
    }
    return s;
}
int main(void) {
    /* f(2): jump into while body: s=5, i=2, condition fails, s+=1 -> 6
       f(1): while condition false at entry, body (and its case) skipped,
             s+=1 -> 1 */
    if (f(2) != 6) return 1;
    if (f(1) != 1) return 2;
    /* g(3): s=30, then 2 (i=1), 40 (i=2), condition fails -> 72
       g(4): jump straight to case 4: s=40 (i=1), condition holds,
             s+=2 (i=2), 40 (i=3), condition fails -> 82 */
    if (g(3) != 72) return 3;
    if (g(4) != 82) return 4;
    return 0;
}
