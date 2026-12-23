// std: gnu23

#include <stdio.h>

_Static_assert(__builtin_clrsb(-1) == 31, "sign");
_Static_assert(__builtin_clrsbll(1) == 62, "sign");
_Static_assert(__builtin_clzg((unsigned char)1) == 7, "precision");
_Static_assert(__builtin_ctzg((unsigned short)0, -1) == -1, "fallback");
_Static_assert(__builtin_stdc_bit_ceil((unsigned short)17) == 32, "ceil");
_Static_assert(__builtin_stdc_bit_width(0ULL) == 0, "zero width");
_Static_assert(__builtin_stdc_rotate_left((unsigned char)0x80, 1) == 1, "rotate");
_Static_assert(__builtin_types_compatible_p(
    __typeof__(__builtin_stdc_bit_floor((unsigned short)4)), unsigned short), "floor type");
_Static_assert(__builtin_types_compatible_p(
    __typeof__(__builtin_stdc_has_single_bit(1U)), _Bool), "single bit type");

int main(void) {
    volatile unsigned char small = 0x81, zero = 0, full = 0xff;
    volatile unsigned short mid = 0x100;
    volatile unsigned long long large = 1ULL << 63;
    volatile signed char sign = -16;
    volatile long value = -5;
    int effects = 0;
    printf("%d %d %d %d %d %d %d\n", __builtin_clzg(small), __builtin_ctzg(mid),
           __builtin_clrsbg(sign), __builtin_ffsg(sign), __builtin_popcountg(large),
           __builtin_parityg(small), __builtin_clrsbl(value));
    printf("%d\n", __builtin_clzg(small, ++effects));
    printf("%d\n", __builtin_ctzg(zero, ++effects));
    printf("%d\n", effects);
    printf("%u %u %u %u %u %d\n",
           __builtin_stdc_bit_ceil((unsigned)small),
           (unsigned)__builtin_stdc_bit_floor(small), __builtin_stdc_bit_width(mid),
           __builtin_stdc_count_ones(small), __builtin_stdc_count_zeros(small),
           __builtin_stdc_has_single_bit(large));
    printf("%u %u %u %u %u %u %u %u\n",
           __builtin_stdc_first_leading_one(small), __builtin_stdc_first_leading_zero(full),
           __builtin_stdc_first_trailing_one(zero), __builtin_stdc_first_trailing_zero(small),
           __builtin_stdc_leading_ones(full), __builtin_stdc_leading_zeros(zero),
           __builtin_stdc_trailing_ones(full), __builtin_stdc_trailing_zeros(zero));
    printf("%u %u %llu\n",
           (unsigned)__builtin_stdc_rotate_left(small, 9),
           (unsigned)__builtin_stdc_rotate_right(small, 8),
           __builtin_stdc_rotate_left(large, 1));
    struct { unsigned a : 3; int b : 4; } bits = { 1, -2 };
    printf("%d %d %u %u\n", __builtin_clzg(bits.a), __builtin_clrsbg(bits.b),
           __builtin_stdc_bit_width(bits.a), (unsigned)__builtin_stdc_rotate_left(bits.a, 4));
    return 0;
}
