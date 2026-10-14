// Case labels must fold with C integer conversions: an `unsigned int` operand
// makes comparisons, shifts, and division unsigned, and its arithmetic wraps
// at 32 bits. Each switch reaches `default` only if the label folded wrong.
// Returns 0.

int main(void) {
    // -1u is UINT_MAX, so the comparison is 1
    switch (1) {
        case (-1u > 1):
            break;
        default:
            return 1;
    }
    // a logical shift of UINT_MAX leaves only the top bit: 1
    switch (1) {
        case (-1u >> 31):
            break;
        default:
            return 2;
    }
    // (UINT_MAX - 1) / 2 is INT_MAX
    switch (2147483647) {
        case (-2u / 2):
            break;
        default:
            return 3;
    }
    // 0u - 1 wraps to UINT_MAX, which equals the `long` 4294967295
    switch (1) {
        case (0u - 1 == 4294967295):
            break;
        default:
            return 4;
    }
    return 0;
}
