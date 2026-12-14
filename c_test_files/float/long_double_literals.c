/* long double constants are x87 extended (64-bit significand), each rounded
   once, straight from its digits: identities that hold in long double but
   not in double, the exact binary value of decimal constants (compared
   against hex constants that spell the same bits), and the range edges. */

int main(void) {
    /* precision: 2^-63 is the last bit of 1.0L, 2^-64 a tie to even */
    if (1.0L + 0x1p-60L == 1.0L) return 1;
    if (1.0L + 0x1p-63L == 1.0L) return 2;
    if (1.0L + 0x1p-64L != 1.0L) return 3;
    if (1.0L + 0x1.8p-64L != 1.0L + 0x1p-63L) return 4;
    if ((double)(1.0L + 0x1p-60L) != 1.0) return 5;
    if (sizeof 1.0L != 16 || sizeof(long double) != 16) return 6;
    if (_Alignof(long double) != 16) return 7;

    /* decimal constants round to nearest, once */
    if (0.1L != 0x1.999999999999999ap-4L) return 10;
    if (0.1L == 0.1) return 11;
    if (2.5L != 0x1.4p1L) return 12;
    if (0.3333333333333333333333333L != 0x1.5555555555555556p-2L) return 13;
    if (6.02214076e23L != 0x1.fe185ca57c517318p+78L) return 14;
    if (123456789012345678901234567890.0L != 0x1.8ee90ff6c373e0eep+96L) return 15;
    /* 2^64 + 1 ties down to even, 2^64 + 3 ties up to even */
    if (18446744073709551617.0L != 0x1p64L) return 16;
    if (18446744073709551619.0L != 0x1.0000000000000004p64L) return 17;
    /* a digit far past the significand still breaks a tie */
    if (1.00000000000000000005421010862427522170037264004349708557128906250000001L
        != 1.0L + 0x1p-63L)
        return 18;
    if (1.0000000000000000000542101086242752217003726400434970855712890625L != 1.0L)
        return 19;

    /* range: the largest finite value, overflow to infinity, subnormals */
    long double max = 1.18973149535723176502e+4932L;
    if (max != 0x1.fffffffffffffffep16383L) return 20;
    if (max * 2 != max * 4 || max * 2 <= max) return 21;
    if (max + max / 0x1p64L != max * 2) return 22;
    long double tiny = 3.64519953188247460253e-4951L;
    if (tiny != 0x1p-16445L || tiny / 2 != 0) return 23;
    if (1.8225997659412373013e-4951L != tiny) return 24;
    if (3.3621031431120935063e-4932L != 0x1p-16382L) return 26;
    if (3.3621031431120935063e-4932L / 4 != 0x1p-16384L) return 27;
    if (0e5L != 0) return 28;

    /* every spelling of the suffix */
    if (1000.5l != 1000.5L || .5L != 0.5l || 5.L != 5.0L || 1e1L != 10) return 30;
    if (0x1.8p1l != 3.0L) return 31;

    /* a constant immediately cast to an integer type folds (6.6p6), read
       at its full precision */
    int arr[(int)3.99L];
    _Static_assert((int)1.9L == 1 && -(int)1.9L == -1, "truncates");
    _Static_assert((unsigned long long)18446744073709551615.0L == 18446744073709551615ULL,
                   "every u64 is exact");
    _Static_assert((long long)0x1.fffffffffffffffcp62L == 9223372036854775807LL, "i64 maximum");
    _Static_assert((long long)9007199254740993.0L == 9007199254740993LL, "past double");
    _Static_assert((_Bool)0x1p-16445L == 1 && (_Bool)0.0L == 0, "bool tests against 0");
    _Static_assert(sizeof(1.0L) == 16, "sizeof needs no evaluation");
    if (sizeof arr != 3 * sizeof(int)) return 32;
    switch (2) {
    case (int)2.5L:
        break;
    default:
        return 33;
    }
    return 0;
}
