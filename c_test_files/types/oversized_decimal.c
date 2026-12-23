#include <stdio.h>

int main(void) {
    unsigned long long a = 18446744073709551615;
    unsigned long long b = 9223372036854775808;
    unsigned long long c = 18446744073709551615L;
    unsigned long long d = 9223372036854775808LL;
    if (18446744073709551615 == 0) {
        return 1;
    }
    if (9223372036854775808 <= 0) {
        return 2;
    }
    if ((9223372036854775808 - 1) != 9223372036854775807) {
        return 3;
    }
    if ((18446744073709551615 / 2) != 9223372036854775807) {
        return 4;
    }
    printf("%llu %llu %llu %llu\n", a, b, c, d);
    return 0;
}
