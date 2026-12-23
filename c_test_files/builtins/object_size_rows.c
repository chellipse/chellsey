// std: gnu17
int main(void) {
    struct { char buf[4]; int tail; } s;
    if (__builtin_object_size(&s.buf[4], 0) != sizeof s.tail) return 1;
    if (__builtin_object_size(&s.buf[4], 1) != 0) return 2;

    char rows[3][4];
    if (__builtin_object_size(&rows[1], 1) != 8) return 3;
    if (__builtin_object_size(&rows[1][2], 1) != 2) return 4;
    if (__builtin_object_size(&rows[1][4], 2) != 4) return 5;
    if (__builtin_object_size(&rows[1][4], 3) != 0) return 6;
    return 0;
}
