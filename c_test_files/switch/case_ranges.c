/* GNU case ranges (`case lo ... hi:`): signed, unsigned, 64-bit, huge spans,
   singletons, empty ranges, fallthrough, and nested switches. */

int classify_int(int x) {
    switch (x) {
    case -1000000000 ... -11:
        return 1;
    case -10 ... -1:
        return 2;
    case 0:
        return 3;
    case 1 ... 5:
        return 4;
    case 6 ... 6:
        return 5;
    case 20 ... 10:
        /* empty range: never matches */
        return 99;
    case 15:
        /* does not overlap with empty range 20 ... 10 */
        return 6;
    case 20:
        /* endpoint of empty range is free too */
        return 7;
    default:
        return 8;
    }
}

int classify_u64(unsigned long long x) {
    switch (x) {
    case 0ULL ... 10ULL:
        return 1;
    case (~0ULL - 10ULL) ... ~0ULL:
        return 2;
    case 100ULL ... 50ULL:
        return 99;
    default:
        return 3;
    }
}

int classify_u32(unsigned int x) {
    switch (x) {
    case -5 ... 5:
        /* in unsigned int, -5 is 0xFFFFFFFB > 5, so this range is empty */
        return 99;
    case 0u ... 5u:
        return 1;
    case 0xFFFFFFF0u ... 0xFFFFFFFFu:
        return 2;
    default:
        return 3;
    }
}

int fallthrough_test(int x) {
    int acc = 0;
    switch (x) {
    case 1 ... 3:
        acc += 10;
        __attribute__((fallthrough));
    case 4 ... 6:
        acc += 5;
        /* fallthrough through an empty range */
    case 9 ... 7:
        acc += 1;
        break;
    default:
        acc = -1;
        break;
    }
    return acc;
}

int char_range(char c) {
    switch (c) {
    case 'a' ... 'z':
        return 1;
    case 'A' ... 'Z':
        return 2;
    case '0' ... '9':
        return 3;
    default:
        return 0;
    }
}

int main(void) {
    int fails = 0;

    if (classify_int(-500000000) != 1) fails += 1;
    if (classify_int(-11) != 1) fails += 1;
    if (classify_int(-10) != 2) fails += 1;
    if (classify_int(-1) != 2) fails += 1;
    if (classify_int(0) != 3) fails += 1;
    if (classify_int(1) != 4) fails += 1;
    if (classify_int(3) != 4) fails += 1;
    if (classify_int(5) != 4) fails += 1;
    if (classify_int(6) != 5) fails += 1;
    if (classify_int(15) != 6) fails += 1;
    if (classify_int(20) != 7) fails += 1;
    if (classify_int(7) != 8) fails += 1;

    if (classify_u64(0ULL) != 1) fails += 1;
    if (classify_u64(10ULL) != 1) fails += 1;
    if (classify_u64(11ULL) != 3) fails += 1;
    if (classify_u64(~0ULL - 10ULL) != 2) fails += 1;
    if (classify_u64(~0ULL) != 2) fails += 1;
    if (classify_u64(75ULL) != 3) fails += 1;

    if (classify_u32(3u) != 1) fails += 1;
    if (classify_u32(0xFFFFFFF5u) != 2) fails += 1;
    if (classify_u32(100u) != 3) fails += 1;

    if (fallthrough_test(2) != 16) fails += 1;
    if (fallthrough_test(5) != 6) fails += 1;
    if (fallthrough_test(8) != -1) fails += 1;

    if (char_range('m') != 1) fails += 1;
    if (char_range('Q') != 2) fails += 1;
    if (char_range('7') != 3) fails += 1;
    if (char_range('!') != 0) fails += 1;

    return fails;
}
