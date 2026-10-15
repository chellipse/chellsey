/* `long long`, `signed char` and `unsigned char` are types of their own,
   beside `long` and plain `char` that share their representations: each is
   declared, pointed to, passed and returned as itself. */
long long twice(long long x) { return x * 2; }
signed char neg(signed char c) { return -c; }

int main(void) {
    long long big = 1LL << 40;
    long long *pb = &big;
    *pb = twice(*pb);
    if (big != 1LL << 41) return 1;
    unsigned long long u = 0xFFFFFFFFFFFFFFFFull;
    if (u + 1 != 0) return 2;
    /* `long long` with `unsigned long` balances to `unsigned long long`,
       so -1 compares as the largest value */
    long long m = -1;
    unsigned long one = 1;
    if (m < one) return 3;
    signed char sc = 5;
    signed char *ps = &sc;
    if (neg(*ps) != -5) return 4;
    unsigned char uc = 255;
    unsigned char *pu = &uc;
    if (*pu + 1 != 256) return 5;
    char c = 'a';
    char *pc = &c;
    if (*pc != 97) return 6;
    return 42;
}
