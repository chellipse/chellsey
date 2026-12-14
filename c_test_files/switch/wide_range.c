/* One huge case range (0 ... 100000) with its boundaries and neighbours,
   plus a range far from zero. */
#include <limits.h>

static int classify(int x) {
    switch (x) {
        case 0 ... 100000: return 1;
        case INT_MAX - 5 ... INT_MAX: return 2;
        case 100001: return 3;
        default: return 9;
    }
}

int main(void) {
    int fails = 0;
    if (classify(0) != 1) fails += 1;
    if (classify(50000) != 1) fails += 1;
    if (classify(100000) != 1) fails += 1;
    if (classify(100001) != 3) fails += 1;
    if (classify(100002) != 9) fails += 1;
    if (classify(-1) != 9) fails += 1;
    if (classify(INT_MAX - 5) != 2) fails += 1;
    if (classify(INT_MAX) != 2) fails += 1;
    if (classify(INT_MAX - 6) != 9) fails += 1;
    return fails;
}
