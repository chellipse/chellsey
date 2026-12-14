/* Unsigned 64-bit discriminant: cases at and above 2^63, where the values
   are negative as i64 bit patterns, plus a wrapping range at the top. */
static int classify(unsigned long long x) {
    switch (x) {
        case 0ULL: return 1;
        case 0x7FFFFFFFFFFFFFFFULL: return 2;
        case 0x8000000000000000ULL: return 3;
        case (~0ULL - 2ULL) ... ~0ULL: return 4;
        case 42ULL: return 5;
        default: return 9;
    }
}

int main(void) {
    int fails = 0;
    if (classify(0ULL) != 1) fails += 1;
    if (classify(42ULL) != 5) fails += 1;
    if (classify(0x7FFFFFFFFFFFFFFFULL) != 2) fails += 1;
    if (classify(0x8000000000000000ULL) != 3) fails += 1;
    if (classify(~0ULL - 2ULL) != 4) fails += 1;
    if (classify(~0ULL - 1ULL) != 4) fails += 1;
    if (classify(~0ULL) != 4) fails += 1;
    if (classify(0x8000000000000001ULL) != 9) fails += 1;
    if (classify(~0ULL - 3ULL) != 9) fails += 1;
    return fails;
}
