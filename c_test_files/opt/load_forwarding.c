/* Repeated loads and stored values that a load-forwarding pass may or may
   not reuse: writes through pointers that really alias at run time, byte
   writes into the middle of a wider object, calls that change globals and
   escaped locals, narrow stores read back with their extension, struct
   copies over a loaded field, loop-invariant loads with and without a
   store to them in the loop, and loads at negative offsets. */
int printf(const char *, ...);

struct rec {
    long a;
    int b;
    short c;
    signed char d;
    unsigned char e;
    long tail[3];
};

static long glob = 5;
static long *glob_ptr = &glob;

static void bump_glob(void) { *glob_ptr += 10; }
static void bump_local(long *p) { *p += 100; }

static long alias_store(long *p, long *q) {
    long x = *p;
    *q = x + 1;
    return x + *p;
}

static long byte_patch(long v) {
    long x = v;
    long first = x;
    unsigned char *bytes = (unsigned char *)&x;
    bytes[1] = 0xab;
    return first ^ x;
}

static long calls_in_between(void) {
    long local = 7;
    long before = glob + local;
    bump_glob();
    bump_local(&local);
    return before * 1000 + glob + local;
}

static long narrow(struct rec *r, long big) {
    r->d = (signed char)(big & 0xff);
    r->e = (unsigned char)(big & 0xff);
    r->c = (short)(big & 0xffff);
    r->b = (int)(big & 0x7fffffff);
    return r->d * 1000000L + r->e * 10000L + r->c + r->b;
}

static long copy_over(struct rec *r, const struct rec *src) {
    long before = r->a + r->tail[1];
    *r = *src;
    return before * 100 + r->a + r->tail[1];
}

static long branches(struct rec *r, int flag, long *other) {
    long sum = r->a;
    if (flag & 1)
        r->b += 3;
    else
        *other = 9;
    sum += r->a;
    if (flag & 2)
        r->tail[0] = sum;
    return sum + r->a + r->b + r->tail[0];
}

static long loops(struct rec *r, long *alias, int n) {
    long acc = 0;
    for (int i = 0; i < n; i++) {
        acc += r->a;
        r->tail[2] = acc;
    }
    for (int i = 0; i < n; i++) {
        acc += r->a;
        if (i == 2)
            *alias = acc;
    }
    return acc;
}

static long negative(long *mid) {
    long v = mid[-1];
    mid[1] = v * 2;
    return v + mid[-1] + mid[1] + mid[0];
}

static int volatile_reads(volatile int *p, int n) {
    int total = 0;
    for (int i = 0; i < n; i++) {
        total += *p;
        *p = *p + 1;
    }
    return total;
}

int main(void) {
    long a = 3;
    printf("alias same %ld\n", alias_store(&a, &a));
    long b = 3, c = 0;
    long res = alias_store(&b, &c);
    printf("alias other %ld %ld\n", res, c);
    printf("byte %ld\n", byte_patch(0x1122334455667788L));
    printf("calls %ld\n", calls_in_between());

    struct rec r = {1, 2, 3, 4, 5, {6, 7, 8}};
    printf("narrow %ld\n", narrow(&r, 0x1234fedcL));
    printf("narrow %ld\n", narrow(&r, 0x7f7f8081L));
    struct rec src = {40, 41, 42, 43, 44, {45, 46, 47}};
    printf("copy %ld\n", copy_over(&r, &src));
    for (int flag = 0; flag < 4; flag++) {
        long other = 0;
        res = branches(&r, flag, &other);
        printf("branches %d %ld %ld\n", flag, res, other);
    }
    printf("branches self %ld\n", branches(&r, 0, &r.a));
    printf("loops %ld\n", loops(&r, &c, 5));
    res = loops(&r, &r.a, 5);
    printf("loops alias %ld %ld\n", res, r.a);
    long arr[3] = {10, 20, 30};
    res = negative(&arr[1]);
    printf("negative %ld %ld\n", res, arr[2]);
    int cell = 4;
    int vres = volatile_reads(&cell, 5);
    printf("volatile %d %d\n", vres, cell);
    return 0;
}
