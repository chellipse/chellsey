/* A dense 0..80 switch shaped like an interpreter dispatch loop: every
   opcode-sized value has a case, no default gap inside the range. */
static int step(int op, int acc) {
    switch (op) {
#define CASES(a, b) \
    case a: acc += a; break; case b: acc += b; break;
        CASES(0, 1) CASES(2, 3) CASES(4, 5) CASES(6, 7) CASES(8, 9)
        CASES(10, 11) CASES(12, 13) CASES(14, 15) CASES(16, 17) CASES(18, 19)
        CASES(20, 21) CASES(22, 23) CASES(24, 25) CASES(26, 27) CASES(28, 29)
        CASES(30, 31) CASES(32, 33) CASES(34, 35) CASES(36, 37) CASES(38, 39)
        CASES(40, 41) CASES(42, 43) CASES(44, 45) CASES(46, 47) CASES(48, 49)
        CASES(50, 51) CASES(52, 53) CASES(54, 55) CASES(56, 57) CASES(58, 59)
        CASES(60, 61) CASES(62, 63) CASES(64, 65) CASES(66, 67) CASES(68, 69)
        CASES(70, 71) CASES(72, 73) CASES(74, 75) CASES(76, 77) CASES(78, 79)
        case 80:
            acc += 80;
            break;
        default:
            acc += 1000;
            break;
    }
    return acc;
}

int main(void) {
    int fails = 0;
    for (int op = -3; op <= 84; op++) {
        int want = (op >= 0 && op <= 80) ? 100 + op : 1100;
        if (step(op, 100) != want) fails += 1;
    }
    return fails;
}
