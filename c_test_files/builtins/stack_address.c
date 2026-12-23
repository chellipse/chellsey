static __attribute__((noinline)) int check_frame(void *caller_frame, void *caller_return) {
    void *frame = __builtin_frame_address(0);
    void *ret = __builtin_return_address(0);
    if (!frame || !ret || frame == caller_frame || ret == caller_return) return 1;
    if (__builtin_frame_address(0) != frame) return 2;
    if (__builtin_extract_return_addr(__builtin_return_address(0)) != ret) return 3;
    return 0;
}

int main(void) {
    int n = 0, a[3];
    __builtin_prefetch(a + n++);
    __builtin_prefetch(a + n++, 1, 3);
    if (n != 2) return 4;

    void *frame = __builtin_frame_address(0);
    void *ret = __builtin_return_address(0);
    void *addresses[] = { ret };
    void **p = addresses;
    if (__builtin_extract_return_addr(*p++) != ret || p != addresses + 1) return 5;
    if (__builtin_extract_return_addr((void *)0) != (void *)0) return 6;
    return check_frame(frame, ret);
}
