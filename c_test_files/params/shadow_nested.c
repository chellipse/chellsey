/* A parameter shares the body's outermost scope (6.2.1p4) and may be shadowed
   in nested blocks and `for`-clauses while preserving its value outside; an
   unnamed parameter (6.9.1p6) keeps its argument slot without binding a name. */
int compute(int, int p, int q) {
    int sum = p + q;
    {
        int p = 10;
        sum += p + q;
        for (int p = 1; p <= 2; p++) {
            int q = p * 3;
            sum += q;
        }
        if (p != 10) return 100;
    }
    return sum + p + q;
}

int main(void) {
    /* p=4, q=5: sum = 9 + 15 + (3 + 6) = 33; return 33 + 4 + 5 = 42 */
    return compute(99, 4, 5);
}
