/* A signed value converting to a *wider* unsigned type still changes value:
   it wraps into the target's range, so (unsigned short)(char)-1 is 65535,
   not -1. Converting in registers (casts, call arguments) must agree with
   converting through memory. */
unsigned int pass(unsigned int x) { return x; }

int main(void) {
    char c = -1;
    signed char sc = -2;
    short s = -3;
    int i = -4;
    int r = 0;
    if ((unsigned short)c == 65535) r += 1;
    if ((unsigned int)sc == 4294967294u) r += 2;
    if ((unsigned short)c + 1 == 65536) r += 4;
    if (pass(s) == 4294967293u) r += 8;
    if ((unsigned long)i == 18446744073709551612ul) r += 16;
    unsigned short us = s;
    if (us == 65533) r += 32;
    return r;
}
