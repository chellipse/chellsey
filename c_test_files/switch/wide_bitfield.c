/* Switch on a wide (>32-bit) bit-field discriminant: the unpromoted
   40-bit value is what the cases dispatch on. */
struct Wide {
    unsigned long long v : 40;
    unsigned int w : 20;
};

struct WideSigned {
    long long v : 40;
};

static int classify(struct Wide s) {
    switch (s.v) {
        case 0ULL: return 1;
        case 5000000000ULL: return 2; /* > 2^32, fits 40 bits */
        case 0xFFFFFFFFFFULL: return 3; /* 2^40 - 1 */
        case 100ULL ... 200ULL: return 4;
        default: return 9;
    }
}

static int classify_signed(struct WideSigned s) {
    switch (s.v) {
        case -1LL: return 1;
        case 5000000000LL: return 2;
        case -5000000000LL: return 3;
        default: return 9;
    }
}

int main(void) {
    int fails = 0;
    struct Wide a = {0ULL, 1u};
    struct Wide b = {5000000000ULL, 2u};
    struct Wide c = {0xFFFFFFFFFFULL, 3u};
    struct Wide d = {150ULL, 4u};
    struct Wide e = {201ULL, 5u};
    if (classify(a) != 1) fails += 1;
    if (classify(b) != 2) fails += 1;
    if (classify(c) != 3) fails += 1;
    if (classify(d) != 4) fails += 1;
    if (classify(e) != 9) fails += 1;

    struct WideSigned x = {-1LL};
    struct WideSigned y = {5000000000LL};
    struct WideSigned z = {-5000000000LL};
    struct WideSigned w = {0LL};
    if (classify_signed(x) != 1) fails += 1;
    if (classify_signed(y) != 2) fails += 1;
    if (classify_signed(z) != 3) fails += 1;
    if (classify_signed(w) != 9) fails += 1;
    return fails;
}
