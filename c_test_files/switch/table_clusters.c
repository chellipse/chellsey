int cluster_step(int op, int acc) {
    switch (op) {
        case -1000000: return 11;
        case -12: return acc + 1;
        case -11: return acc + 2;
        case -9 ... -8: return acc + 4;
        case -7: return acc + 6;
        case -6: return acc + 7;
        case 100: return acc + 10;
        case 101: return acc + 20;
        case 102: return acc + 30;
        case 103: return acc + 40;
        case 104: return acc + 50;
        case 2147483647: return 22;
        default: return acc - 1;
    }
}

static int in_loop(void) {
    int acc = 0;
    for (int i = -1; i < 7; ++i) {
        switch (i) {
            case 0: acc += 1;
                __attribute__((fallthrough));
            case 1: acc += 2; break;
            case 2: acc += 4;
                __attribute__((fallthrough));
            case 3: acc += 8; break;
            case 4: acc += 16; break;
            case 5: acc += 32; break;
            default: acc += 64; break;
        }
    }
    return acc;
}

int main(void) {
    const int negative[] = {-1, 1, 2, -1, 4, 4, 6, 7, -1};
    const int positive[] = {-1, 10, 20, 30, 40, 50, -1};
    for (int i = 0; i < 9; ++i)
        if (cluster_step(i - 13, 100) != 100 + negative[i]) return 1;
    for (int i = 0; i < 7; ++i)
        if (cluster_step(i + 99, 100) != 100 + positive[i]) return 2;
    if (cluster_step(-1000000, 100) != 11 ||
        cluster_step(2147483647, 100) != 22 ||
        cluster_step(0, 100) != 99) return 3;
    return in_loop() != 201;
}
