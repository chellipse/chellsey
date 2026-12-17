/* C17 6.9.1p10: on entry to a function definition, the size expressions of
   every variably modified parameter are evaluated — including an outermost
   VLA bound that array-to-pointer adjustment discards — in parameter order.
   A prototype without a definition evaluates nothing. */
int printf(const char *, ...);

static int order_log = 0;

static int step(int *p, int tag) {
    order_log = order_log * 10 + tag;
    return (*p)++;
}

static int bump(int i, int a[i++]) {
    (void)a;
    return i;
}

static int two_dims(int i, int j, int a[i++][j++]) {
    return (int)sizeof(a[0]) * 10000 + i * 100 + j;
}

static int ptr_vla(int i, int (*p)[i++]) {
    return (int)sizeof(*p) * 100 + i;
}

static int multi_params(int i, int k, int a[step(&i, 1)], int b[step(&i, 2)][k],
                        int (*p)[step(&i, 3)]) {
    (void)a;
    return (int)sizeof(b[0]) * 10000 + (int)sizeof(*p) * 100 + i;
}

static int qual_static(int i, int a[const restrict static i++]) {
    return a[0] + i;
}

static int proto_only(int i, int a[i++]);
static int proto_only(int i, int a[4]) {
    return a[0] + i;
}

int main(void) {
    int arr[20];
    for (int k = 0; k < 20; k++)
        arr[k] = k + 1;
    int mat[5][6];
    for (int r = 0; r < 5; r++)
        for (int c = 0; c < 6; c++)
            mat[r][c] = r * 10 + c;

    int r1 = bump(10, arr);
    int r2 = two_dims(3, 6, mat);
    int r3 = ptr_vla(4, (int (*)[4])arr);
    order_log = 0;
    int r4 = multi_params(2, 3, arr, (int (*)[3])arr, (int (*)[4])arr);
    int log4 = order_log;
    int r5 = qual_static(7, arr);
    int r6 = proto_only(9, arr);

    printf("bump=%d two=%d ptr=%d multi=%d log=%d qs=%d proto=%d\n",
           r1, r2, r3, r4, log4, r5, r6);
    return 0;
}
