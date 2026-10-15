/* Arguments are full expressions, evaluated (with their side effects) before
   the call. The locals mutated in the argument list must reach the callee.
   Argument evaluations are unsequenced relative to each other, so only one
   argument touches `x` (6.5p2): reading it in another would be undefined. */
int diff(int a, int b) {
    return a - b;
}

int main(void) {
    int x = 10;
    int r = diff(x = x + 5, 3); /* the assigned value is the argument: 15 - 3 */
    return r + x;               /* the side effect landed: 12 + 15 = 27 */
}
