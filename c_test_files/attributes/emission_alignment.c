int printf(const char *, ...);

#if !__has_attribute(aligned) || !__has_attribute(__hot__) || !__has_attribute(cold)
#error missing GNU function attributes
#endif

unsigned char prefix __attribute__((section(".probe_align"))) = 1;
int small __attribute__((section(".probe_align"), aligned(2))) = 7;
char array[32] __attribute__((aligned(2)));

int wide(void) __attribute__((aligned(64)));
__attribute__((section(".probe_code_align"))) int narrow(void) {
    return 3;
}
__attribute__((section(".probe_code_align"))) int wide(void) {
    return 29;
}

__attribute__((cold, noinline)) int cold_path(void) {
    return 5;
}
__attribute__((hot, noinline)) int hot_path(void) {
    return 11;
}

int main(void) {
    int local __attribute__((aligned(2))) = 13;
    _Static_assert(__alignof__(local) == 2, "local alignment");
    _Static_assert(__alignof__(small) == 2, "global alignment");
    _Static_assert(__alignof__(array) == 2, "array alignment");
    _Static_assert(__alignof__(wide) == 64, "function alignment");
    printf("%d %d %d %d\n", small + local, narrow(), wide(), cold_path() + hot_path());
    return 0;
}
