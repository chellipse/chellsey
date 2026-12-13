/* `sizeof unary-expression` (N3220 6.5.4.5): integer promotions via unary `+`,
   parse disambiguation between `(type-name)` and parenthesized expressions,
   and expression-type rules. */
int main(void) {
    bool b = true;
    char c = 1;
    unsigned char uc = 2;
    short s = 3;
    unsigned short us = 4;
    int i = 5;
    unsigned int u = 6u;
    long l = 7L;

    if (sizeof b != 1) return 1;
    if (sizeof c != 1) return 2;
    if (sizeof(c) != 1) return 3;
    if (sizeof((c)) != 1) return 4;
    if (sizeof s != 2) return 5;
    if (sizeof i != 4) return 6;
    if (sizeof l != 8) return 7;

    /* Unary `+` performs integer promotions (N3220 6.5.4.3p2). */
    if (sizeof +b != 4) return 8;
    if (sizeof +c != 4) return 9;
    if (sizeof +uc != 4) return 10;
    if (sizeof +s != 4) return 11;
    if (sizeof +us != 4) return 12;
    if (sizeof +u != 4) return 13;
    if (sizeof +l != 8) return 14;
    if (sizeof -c != 4) return 15;
    if (sizeof ~c != 4) return 16;
    if (sizeof !l != 4) return 17;

    /* Literals and casts. */
    if (sizeof 0 != 4) return 18;
    if (sizeof 0L != 8) return 19;
    if (sizeof true != 1) return 20;
    if (sizeof 'a' != 4) return 21;
    if (sizeof((long)0) != 8) return 22;
    if (sizeof((short)1) != 2) return 23;

    /* Disambiguation: `sizeof(type)` binds before binary operators. */
    if (sizeof(int) + 1 != 5) return 24;
    if (sizeof(int) * 2 != 8) return 25;
    if (!(sizeof(int) - 5 > 0)) return 26;
    if ((int)sizeof(long) != 8) return 27;

    /* Postfix and dereference operands. */
    if (sizeof((int *)0)[0] != 4) return 28;
    if (sizeof *(short *)0 != 2) return 29;
    if (sizeof(1, (short)2) != 2) return 30;
    if (sizeof(1 ? c : l) != 8) return 31;
    if (sizeof *(1 ? (void *)0 : (int *)0) != 4) return 32;
    if (sizeof *(1 ? (int (*)[3])0 : (int (*)[])0) != 12) return 33;
    if (sizeof sizeof c != 8) return 34;
    if (sizeof alignof(char) != 8) return 35;

    return 0;
}
