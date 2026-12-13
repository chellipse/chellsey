/* Expression typing inside `sizeof` (N3220 6.3.1.1, 6.3.1.8, 6.5.4.5):
   integer promotions apply to binary/unary operands, but not to
   assignment, `++`/`--`, cast, or function-call results. */
char give_char(void) { return 1; }
short give_short(void) { return 1; }

int main(void) {
    char c = 1;
    unsigned char uc = 2;
    short s = 3;
    unsigned short us = 4;
    _Bool b = 1;

    /* Binary operators and unary `+`/`-`/`~`/`!` promote narrow types. */
    if (sizeof(c + c) != 4) return 1;
    if (sizeof(c + uc) != 4) return 2;
    if (sizeof(s + s) != 4) return 3;
    if (sizeof(us + us) != 4) return 4;
    if (sizeof(b + b) != 4) return 5;
    if (sizeof(c << 1) != 4) return 6;
    if (sizeof(s >> 1) != 4) return 7;
    if (sizeof(+uc) != 4) return 8;
    if (sizeof(-s) != 4) return 9;
    if (sizeof(~us) != 4) return 10;
    if (sizeof(c == 1) != 4) return 11;
    if (sizeof(c && b) != 4) return 12;

    /* No promotion for assignment, compound assignment, or `++`/`--`. */
    if (sizeof(c = 1) != 1) return 13;
    if (sizeof(s = 1) != 2) return 14;
    if (sizeof(c++) != 1) return 15;
    if (sizeof(++c) != 1) return 16;
    if (sizeof(s--) != 2) return 17;
    if (sizeof(c += 1) != 1) return 18;
    if (sizeof(s <<= 1) != 2) return 19;

    /* Casts and function calls keep their stated result type. */
    if (sizeof((char)1) != 1) return 20;
    if (sizeof((short)1) != 2) return 21;
    if (sizeof((char)1 + 1) != 4) return 22;
    if (sizeof(give_char()) != 1) return 23;
    if (sizeof(give_short()) != 2) return 24;
    if (sizeof(+give_char()) != 4) return 25;

    /* Ternary and comma: usual conversions / last operand's type. */
    if (sizeof(1 ? c : s) != 4) return 26;
    if (sizeof(1 ? c : 1L) != 8) return 27;
    if (sizeof(1 ? (char)1 : (short)1) != 4) return 28;
    if (sizeof(1 ? 1u : c) != 4) return 29;
    if (sizeof(1, c) != 1) return 30;
    if (sizeof(1, 1L) != 8) return 31;

    /* Character constants have type `int`. */
    if (sizeof('a') != 4) return 32;
    if (sizeof('a' + 1) != 4) return 33;
    return 0;
}
