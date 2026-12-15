static int unrolled_count(int n) {
    if (n <= 0) return 0;
    int rounds = 1 + (n - 1) / 8;
    int count = 0;
    switch (n % 8) {
        case 0: do {
            ++count;
        case 7: ++count;
        case 6: ++count;
        case 5: ++count;
        case 4: ++count;
        case 3: ++count;
        case 2: ++count;
        case 1: ++count;
        } while (--rounds > 0);
    }
    return count;
}

int main(void) {
    for (int n = 0; n <= 31; ++n)
        if (unrolled_count(n) != n) return 1;
    return 0;
}
