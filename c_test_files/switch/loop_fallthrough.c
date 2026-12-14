/* A switch in a loop whose cases fall through into shared accumulators. */
static int run(void) {
    int acc = 0;
    for (int i = 0; i < 12; i++) {
        switch (i % 4) {
            case 0:
                acc += 1;
                __attribute__((fallthrough));
            case 1:
                acc += 10;
                break;
            case 2:
                acc += 100;
                __attribute__((fallthrough));
            case 3:
                acc += 1000;
                break;
            default:
                acc = -1;
                break;
        }
    }
    return acc;
}

int main(void) {
    /* i%4 cycles 0,1,2,3 three times: (1+10) + 10 + (100+1000) + 1000 per
       cycle of 4 = 2121; three cycles = 6363 */
    return run() != 6363;
}
