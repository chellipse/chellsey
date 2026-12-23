// std: gnu17

#include <stdint.h>
#include <stdio.h>
#include <string.h>

static double q = __builtin_nan("-0x123");
static double s = __builtin_nans("");
static float f = __builtin_nansf("23");
static long double l = __builtin_nansl("042");
static const char *volatile tag = "0x123";

int main(void) {
    uint64_t qbits, sbits, lb, runtime_bits;
    uint32_t fb;
    uint16_t le;
    double runtime = __builtin_nan(tag);
    memcpy(&qbits, &q, sizeof qbits);
    memcpy(&sbits, &s, sizeof sbits);
    memcpy(&fb, &f, sizeof fb);
    memcpy(&lb, &l, sizeof lb);
    memcpy(&le, (char *)&l + sizeof lb, sizeof le);
    memcpy(&runtime_bits, &runtime, sizeof runtime_bits);
    printf("%llx %llx %x %llx %x %llx\n", (unsigned long long)qbits,
           (unsigned long long)sbits, fb, (unsigned long long)lb,
           (unsigned)le, (unsigned long long)runtime_bits);
    float temp = __builtin_nansf("0x8000000000001");
    memcpy(&fb, &temp, sizeof fb);
    printf("%x\n", fb);
    return 0;
}
