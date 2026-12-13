/* Ordinary identifiers and labels occupy separate name spaces (6.2.3): a
   function, parameter, local variable, and goto label may all share one name
   without colliding. */
int target(int target) {
    int sum = 0;
    goto target;
step:
    sum += target;
    target -= 1;
target:
    if (target > 0) {
        int target = 10;
        sum += target;
        goto step;
    }
    return sum;
}

int main(void) {
    /* iterations: (10+3) + (10+2) + (10+1) = 36 */
    int target_val = target(3);
    int loop = 0;
    goto loop;
again:
    loop += 5;
loop:
    if (loop < 15) goto again;
    return target_val + loop; /* 36 + 15 = 51 */
}
