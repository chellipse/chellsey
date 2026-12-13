/* C23 dropped C17 6.8.5p3's constraint: a `for` loop's declaration may also
   declare a function, whose name is in scope for the rest of the loop. Before
   C23 gcc and clang only pedwarn, so chellsey accepts it in every mode (see
   THE_PLAN.org's open policy questions). Returns 0. */

int twice(int x) {
    return 2 * x;
}

int main(void) {
    int sum = 0;
    for (int i = 0, twice(int); i < 4; i++)
        sum += twice(i);
    return sum != 12;
}
