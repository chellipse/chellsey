/* Prefix and postfix ++/-- (6.5.3.1) on narrow types: the new value is
   converted back to the operand's type (6.3.1.2/6.3.1.3), so a signed char
   wraps from 127 to -128, an unsigned short wraps at 65535, and a _Bool
   re-tests against zero — decrementing false yields true. Postfix yields
   the old value in its promoted type; prefix yields the converted new
   value. */
int main(void) {
    char c = 127;
    c++;
    if (c != -128) {
        return 1;
    }
    unsigned char u = 255;
    ++u;
    if (u != 0) {
        return 2;
    }
    short s = 32767;
    ++s;
    if (s != -32768) {
        return 3;
    }
    unsigned short us = 65535;
    us++;
    if (us != 0) {
        return 4;
    }
    unsigned long long ull = 18446744073709551615ull;
    ull++;
    if (ull != 0ull) {
        return 5;
    }
    /* _Bool: ++ on true stays true (converting 2), -- on false becomes true */
    _Bool b = 0;
    b++;
    if (b != 1) {
        return 6;
    }
    b++;
    if (b != 1) {
        return 7;
    }
    b--;
    if (b != 0) {
        return 8;
    }
    b--;
    if (b != 1) {
        return 9;
    }
    /* postfix yields the old (promoted) value, prefix the new converted one */
    char d = 127;
    int old = d++;
    if (old != 127 || d != -128) {
        return 10;
    }
    int now = ++d;
    if (now != -127 || d != -127) {
        return 11;
    }
    unsigned char e = 255;
    int eold = e++;
    if (eold != 255 || e != 0) {
        return 12;
    }
    if (++e != 1) {
        return 13;
    }
    _Bool f = 1;
    int fold = f--;
    if (fold != 1 || f != 0) {
        return 14;
    }
    int fnew = --f; /* (bool)(0 - 1) = true, yielded as 1 */
    if (fnew != 1 || f != 1) {
        return 15;
    }
    return 42;
}
