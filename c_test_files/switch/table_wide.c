#define MIN_SIGNED (-9223372036854775807LL - 1LL)
#define MID_UNSIGNED 0x8000000000000000ULL

static int signed_edge(long long n) {
    switch (n) {
        case MIN_SIGNED: return 1;
        case MIN_SIGNED + 1: return 2;
        case MIN_SIGNED + 2 ... MIN_SIGNED + 3: return 3;
        case MIN_SIGNED + 5: return 4;
        case MIN_SIGNED + 6: return 5;
        default: return 0;
    }
}

static int unsigned_edge(unsigned long long n) {
    switch (n) {
        case MID_UNSIGNED - 2: return 1;
        case MID_UNSIGNED - 1: return 2;
        case MID_UNSIGNED: return 3;
        case MID_UNSIGNED + 1 ... MID_UNSIGNED + 2: return 4;
        case MID_UNSIGNED + 4: return 5;
        default: return 0;
    }
}

int main(void) {
    const int want[] = {1, 2, 3, 3, 0, 4, 5, 0};
    const int unsigned_want[] = {0, 1, 2, 3, 4, 4, 0, 5, 0};
    for (int i = 0; i < 8; ++i)
        if (signed_edge(MIN_SIGNED + i) != want[i]) return 1;
    for (unsigned i = 0; i < 9; ++i)
        if (unsigned_edge(MID_UNSIGNED - 3 + i) != unsigned_want[i]) return 2;
    return signed_edge(0x7fffffffffffffffLL) || unsigned_edge(0) ||
           unsigned_edge(0xffffffffffffffffULL);
}
