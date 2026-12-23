// std: gnu17

int main(void) {
    volatile double d = 4.0;
    volatile float f = 9.0f;
    volatile long double l = 16.0L;
    return __builtin_copysign(d, -0.0) != -4.0 ||
           __builtin_copysignf(f, -0.0f) != -9.0f ||
           __builtin_copysignl(l, -0.0L) != -16.0L ||
           __builtin_sqrtf(f) != 3.0f ||
           __builtin_sqrtl(l) != 4.0L ||
           __builtin_fma(d, 2, 1) != 9.0 ||
           __builtin_fmaf(f, 2, 1) != 19.0f ||
           __builtin_fmal(l, 2, 1) != 33.0L;
}
