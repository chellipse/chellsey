// std: gnu17
struct S {
    int x;
    struct {
        int y;
        char buf[4];
    };
    int z;
};

int main(void) {
    struct S s;
    if (__builtin_object_size(s.buf, 0) != 8) return 1;
    if (__builtin_object_size(&s.buf[1], 1) != 3) return 2;
    if (__builtin_dynamic_object_size(&s.y, 3) != 4) return 3;
    return 0;
}
