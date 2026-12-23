// std: gnu17
struct row {
    char name[4];
    int a[3];
    unsigned x : 4, y : 4;
};

static struct row table[3] = {
    [0 ... 2].name = "abc",
    [1 ... 2].a[1 ... 2] = 5,
    [0 ... 2].x = 2,
    [0 ... 2].y = 4,
};

int main(void) {
    int n = 0;
    struct row rows[3] = {
        [0 ... 2].name = "xyz",
        [0 ... 2].a[1] = ++n, 7,
        [0 ... 2].x = 6,
        [0 ... 2].y = 3,
    };
    if (n != 1) return 1;
    for (int i = 0; i < 3; ++i) {
        if (table[i].name[1] != 'b' || table[i].x != 2 || table[i].y != 4) return 2;
        if (table[i].a[1] != (i ? 5 : 0) || table[i].a[2] != (i ? 5 : 0)) return 3;
        if (rows[i].name[1] != 'y' || rows[i].x != 6 || rows[i].y != 3) return 4;
        if (rows[i].a[1] != 1 || rows[i].a[2] != (i == 2 ? 7 : 0)) return 5;
    }
    return 0;
}
