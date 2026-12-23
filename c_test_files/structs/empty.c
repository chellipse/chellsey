// std: gnu17
// GNU empty structs/unions: size 0, align 1, usable as members, and
// passed/returned by value (no register or stack slot, as in gcc).

struct S {};
struct T {
    struct S s;
    char c;
};
union U {};
union V {
    struct S s;
    int i;
};

struct S g(void) {
    struct S s;
    return s;
}
int take(struct S s, int x) {
    (void)s;
    return x + 1;
}

int main(void) {
    if (sizeof(struct S) != 0) return 1;
    if (_Alignof(struct S) != 1) return 2;
    if (sizeof(struct T) != 1) return 3;
    if (sizeof(union U) != 0) return 4;
    if (sizeof(union V) != 4) return 5;

    struct T t = {{}, 9};
    if (t.c != 9) return 6;

    struct S a;
    struct S b;
    a = b;
    struct S arr[3];
    if (sizeof arr != 0) return 7;

    if (take(a, 41) != 42) return 8;
    if (take(g(), 1) != 2) return 9;
    return 0;
}
