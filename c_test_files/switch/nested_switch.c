/* A switch inside a case of an outer switch, and a switch inside a loop. */
static int classify(int a, int b) {
    switch (a) {
        case 1:
            switch (b) {
                case 10: return 11;
                case 20: return 12;
                default: return 10;
            }
        case 2:
            switch (b) {
                case 10: return 21;
                default: return 20;
            }
        default:
            return 99;
    }
}

int main(void) {
    int fails = 0;
    int total = 0;
    if (classify(1, 10) != 11) fails += 1;
    if (classify(1, 20) != 12) fails += 1;
    if (classify(1, 30) != 10) fails += 1;
    if (classify(2, 10) != 21) fails += 1;
    if (classify(2, 99) != 20) fails += 1;
    if (classify(3, 10) != 99) fails += 1;
    for (int i = 0; i < 5; i++) {
        switch (i) {
            case 0: total += 1; break;
            case 1: total += 2; break;
            case 2: total += 3; break;
            case 3: total += 4; break;
            default: total += 5; break;
        }
    }
    if (total != 15) fails += 1;
    return fails;
}
