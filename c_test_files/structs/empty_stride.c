// std: gnu17
struct Empty {};

static struct Empty pass(struct Empty e, int *count) {
    ++*count;
    return e;
}

int main(void) {
    struct Empty a[3] = {{}, {}, {}};
    struct Empty *p = a;
    int i = 1, calls = 0;
    a[0] = pass(a[i++], &calls);
    if (calls != 1 || i != 2) return 1;
    p++;
    if (p != a || p + 1 != a) return 2;

    int rows[3][0];
    int (*q)[0] = rows;
    q += i;
    return q != &rows[1];
}
