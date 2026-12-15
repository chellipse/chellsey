/* Aggregate copies whose source/destination addresses live in registers
   (the allocated virtual-CFG path loads them into rsi/rdi): staged copies
   must not clobber the other address. */
struct P {
    long a;
    long b;
};

long f(long x) {
    struct P p = {x, x + 1};
    struct P q = p;
    p = q;
    q.a += p.b;
    return q.a + q.b;
}

int main(void) {
    long total = 0;
    for (long i = 0; i < 5; i++) total += f(i);
    /* f(i) = 3i + 2: 2 + 5 + 8 + 11 + 14 = 40 */
    return total != 40;
}
