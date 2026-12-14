/* Ranges and singles mixed, written out of sorted order. */
static int classify(int x) {
    switch (x) {
        case 50: return 6;
        case 10 ... 19: return 2;
        case -7: return 1;
        case 30 ... 39: return 4;
        case 20: return 3;
        case 40 ... 41: return 5;
        default: return 9;
    }
}

int main(void) {
    int fails = 0;
    if (classify(-7) != 1) fails += 1;
    if (classify(10) != 2) fails += 1;
    if (classify(19) != 2) fails += 1;
    if (classify(20) != 3) fails += 1;
    if (classify(35) != 4) fails += 1;
    if (classify(40) != 5) fails += 1;
    if (classify(41) != 5) fails += 1;
    if (classify(50) != 6) fails += 1;
    if (classify(9) != 9) fails += 1;
    if (classify(29) != 9) fails += 1;
    if (classify(-8) != 9) fails += 1;
    if (classify(51) != 9) fails += 1;
    return fails;
}
