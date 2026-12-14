/* Duff-style: many case labels inside a loop body, dispatch lands in the
   middle of the loop and falls through the remaining cases. */
static int run(int n, int start) {
    int acc = 0;
    switch (start) {
        case 0: acc += 1;
        case 1: acc += 2;
        case 2: acc += 4;
        case 3: acc += 8;
        case 4: acc += 16;
        case 5: acc += 32;
        case 6: acc += 64;
        case 7: acc += 128;
        case 8: acc += 256;
        case 9: acc += 512;
        case 10: acc += 1024;
            break;
        default: return -1;
    }
    for (int i = 0; i < n; i++) acc += 1;
    return acc;
}

static int duff_loop(int v) {
    /* case labels nested inside a for body */
    int hits = 0;
    switch (v) {
        case 0:
            for (int i = 0; i < 3; i++) {
                hits += 1;
            case 1:
                hits += 10;
            case 2:
                hits += 100;
                break;
            }
            break;
        default:
            hits = -1;
            break;
    }
    return hits;
}

int main(void) {
    int fails = 0;
    if (run(0, 0) != 2047) fails += 1;
    if (run(0, 5) != 2016) fails += 1;
    if (run(0, 10) != 1024) fails += 1;
    if (run(3, 10) != 1027) fails += 1;
    if (run(0, 11) != -1) fails += 1;
    /* the `break` at case 2 exits the for, so each entry runs its tail once */
    if (duff_loop(0) != 111) fails += 1;
    if (duff_loop(1) != 110) fails += 1;
    if (duff_loop(2) != 100) fails += 1;
    if (duff_loop(9) != -1) fails += 1;
    return fails;
}
