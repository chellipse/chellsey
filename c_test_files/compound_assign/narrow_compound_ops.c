/* Compound assignment (6.5.16.2p3) through narrow types: the operation is
   computed in the common type of the promoted left operand and the right
   operand, then converted back to the left operand's type — so a shifted
   or divided narrow result re-narrows, a _Bool result re-tests against
   zero instead of truncating, and the value of the whole expression is
   the converted, stored value. */
int main(void) {
    unsigned char u = 200;
    u /= 3;
    if (u != 66) {
        return 1;
    }
    u %= 10;
    if (u != 6) {
        return 2;
    }
    char c = -7;
    c /= 2; /* -7 / 2 truncates toward zero: -3, stored back in char */
    if (c != -3) {
        return 3;
    }
    c %= 2;
    if (c != -1) {
        return 4;
    }
    short s = 100;
    s *= 1000; /* 100000 computed in int, converted back: wraps to -31072 */
    if (s != -31072) {
        return 5;
    }
    unsigned char v = 255;
    v <<= 1; /* 510 in int, then 510 mod 256 = 254 */
    if (v != 254) {
        return 6;
    }
    v >>= 1;
    if (v != 127) {
        return 7;
    }
    char d = 100;
    d <<= 1; /* 200 converted back to char: -56 */
    if (d != -56) {
        return 8;
    }
    char n = -16;
    n >>= 2; /* arithmetic shift, sign preserved */
    if (n != -4) {
        return 9;
    }
    /* _Bool compound assignment converts through the != 0 rule (6.3.1.2),
       not truncation: | 256 is true although the low byte is zero */
    _Bool b = 0;
    b |= 256;
    if (b != 1) {
        return 10;
    }
    b &= 0;
    if (b != 0) {
        return 11;
    }
    b = 1;
    b ^= 1;
    if (b != 0) {
        return 12;
    }
    b += 5; /* (bool)(0 + 5) = true */
    if (b != 1) {
        return 13;
    }
    b -= 2; /* (bool)(1 - 2): nonzero, so true again */
    if (b != 1) {
        return 14;
    }
    /* the expression's value is the converted value actually stored */
    unsigned char w = 200;
    int stored = (w += 100);
    if (w != 44 || stored != 44) {
        return 15;
    }
    return 42;
}
