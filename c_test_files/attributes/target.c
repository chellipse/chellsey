// std: gnu17
#include <stdio.h>

/* `target` selects a baseline+extension ISA for one function. gcc
   honours it; a compiler that only emits the baseline may ignore it
   and still be correct — runtime-dispatch clones (the usual use,
   e.g. zstd's BMI2 bodies) run identical code either way. */

__attribute__((target("sse2"))) static int with_sse2(int x) {
    return x * 3 + 1;
}

__attribute__((__target__("lzcnt,bmi,bmi2"))) static int with_bmi2(int x) {
    return x * 5 - 2;
}

__attribute__((target("sse2", "avx"))) static int with_two(int x) {
    return x + 100;
}

int main(void) {
    printf("%d %d %d\n", with_sse2(10), with_bmi2(10), with_two(1));
    return 0;
}
