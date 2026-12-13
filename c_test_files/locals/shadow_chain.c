/* Multi-level shadowing chain across nested blocks, a `for`-clause scope
   (6.8.5.3), and a self-referential initializer whose declarator is already in
   scope for `&x` (6.2.1p7). Every scope restores the outer binding on exit. */
int main(void) {
    int x = 1;
    int sum = x;
    {
        int x = 2;
        sum += x;
        {
            int x = 4;
            sum += x;
            for (int x = 1; x <= 3; x++) {
                int acc = x;
                {
                    int x = 8;
                    sum += x + acc;
                }
            }
            if (x != 4) return 100;
        }
        {
            void *x = &x;
            if (x != (void *)&x) return 101;
        }
        if (x != 2) return 102;
    }
    /* sum = 1 + 2 + 4 + (8+1) + (8+2) + (8+3) = 37; x = 1 -> 38 */
    return sum + x;
}
