// std: c17
// A compound literal initializing a block-scope static object folds
// into that object's static image (its braced list stands in for the
// object's own), including members designating `__func__`.
int printf(const char *, ...);
int strcmp(const char *, const char *);

struct S {
    const char *name;
    int v;
};

int main(void) {
    static struct S ss = (struct S){ __func__, 9 };
    static struct S plain = { "x", 3 };
    static int arr[2] = (int[]){ 4, 5 };
    printf("%s %d %s %d %d %d\n", ss.name, ss.v, plain.name, plain.v, arr[0], arr[1]);
    return strcmp(ss.name, "main") + ss.v - 9 + plain.v - 3 + arr[0] - 4 + arr[1] - 5;
}
