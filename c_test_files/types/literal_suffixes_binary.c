/* Integer constants (6.4.4.1): binary literals (C23), octal and hex
   literals, and every suffix spelling. Magnitude escalation follows the
   base: an unsuffixed binary or octal constant too large for int also
   admits the unsigned types, exactly like a hex constant, so 2^31 in
   binary is a positive unsigned int rather than a negative int. */
int main(void) {
    if (0b1010 != 10 || 0B1111 != 15 || 0b0 != 0) {
        return 1;
    }
    if (0777 != 511 || 017 != 15 || 0xFF != 255 || 0Xff != 255) {
        return 2;
    }
    /* every suffix combination denotes the type it names */
    unsigned long long ull = 1ull + 1ULL + 1llu + 1LLU;
    unsigned long ul = 1ul + 1lu;
    long l = 1l + 1L;
    long long ll = 1ll + 1LL;
    unsigned int u = 1u + 1U;
    if (ull != 4ull || ul != 2ul || l != 2L || ll != 2LL || u != 2u) {
        return 3;
    }
    /* suffixes pin the type: 2^32-1 with u wraps at 32 bits */
    unsigned int w = 4294967295u;
    if (w + 1u != 0u) {
        return 4;
    }
    /* 2^31 written in binary or octal escalates to unsigned int (positive) */
    if (0b10000000000000000000000000000000 <= 0) {
        return 5;
    }
    if (020000000000 <= 0) {
        return 6;
    }
    unsigned int max32 = 0b11111111111111111111111111111111u;
    if (max32 + 1u != 0u) {
        return 7;
    }
    /* ... while the suffixed decimal stays signed long and positive */
    if (2147483648L <= 0) {
        return 8;
    }
    return 42;
}
