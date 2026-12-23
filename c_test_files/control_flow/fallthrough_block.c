// std: gnu17
#include <stdio.h>

// A fallthrough attribute as the last statement of a bare block
// (sqlite's deliberate_fall_through idiom) counts as directly
// preceding the enclosing case label; gcc also accepts it nested in
// a conditional block and as the switch body's last statement.
static int f1(int x) {
    switch (x) {
    case 1: {
        x = 1;
        __attribute__((fallthrough));
    }
    case 2:
        x += 10;
        break;
    default:
        break;
    }
    return x;
}

static int f2(int x) {
    switch (x) {
    case 1:
        if (x) {
            __attribute__((fallthrough));
        }
    case 2:
        x += 100;
        break;
    default:
        break;
    }
    return x;
}

static int f3(int x) {
    switch (x) {
    case 1:
        x = 1;
        __attribute__((fallthrough));
    }
    return x;
}

int main(void) {
    printf("%d %d %d %d %d\n", f1(1), f1(2), f2(1), f3(1), f3(0));
    return 0;
}
