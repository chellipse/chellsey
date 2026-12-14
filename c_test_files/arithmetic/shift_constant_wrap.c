// std: c17
// A signed left shift whose result is not representable (or whose
// left operand is negative) is undefined, but gcc folds it by wrapping
// even in constant expressions under -pedantic-errors, while add and
// mul overflow and out-of-range shift counts stay diagnosed (see
// errors/constants.c).
int printf(const char *, ...);

enum {
    A = 1 << 31,
    B = 3 << 30,
    C = -1 << 1,
    D = (1 << 31) >> 31,
};

int main(void) {
    printf("%d %d %d %d\n", A, B, C, D);
    switch (0) {
        case A:
            return B + 1073741824 + C + 2 + D + 1;
        default:
            return 99;
    }
}
