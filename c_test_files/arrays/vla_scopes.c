/* Variable length arrays: bounds evaluated once when the declaration is
   reached, storage released when its scope is left -- at the block's end,
   each loop iteration, `break`/`continue`, a `goto` out of the scope or
   back before the declaration, and `return`. A loop or a backward `goto`
   that re-enters the declaration reuses the same storage instead of
   growing the stack. Also: variably modified typedefs and pointers, a
   VLA in a switch's case block, a few hundred KiB at once, calls with
   stack arguments while VLAs are live, and recursion with one per frame. */
int printf(const char *, ...);

static long wide(long a, long b, long c, long d, long e, long f, long g, long h, long i) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h + 9 * i;
}

static long squares(int n) {
    int a[n];
    for (int i = 0; i < n; i++)
        a[i] = i * i;
    long s = 0;
    for (int i = 0; i < n; i++)
        s += a[i];
    return s;
}

/* the bound is read once: changing `n` later changes nothing */
static long bound_once(int n) {
    long v[n];
    int m = n;
    n = 1;
    for (int i = 0; i < m; i++)
        v[i] = i + 1;
    long s = 0;
    for (int i = 0; i < m; i++)
        s += v[i];
    return s * 10 + n;
}

static int loop_reuses(int iters, int n) {
    unsigned long first = 0;
    int same = 1;
    long sum = 0;
    for (int k = 0; k < iters; k++) {
        char buf[n];
        buf[0] = (char)k;
        buf[n - 1] = (char)(k >> 3);
        sum += buf[0] + buf[n - 1];
        if (k == 0)
            first = (unsigned long)buf;
        same &= (unsigned long)buf == first;
        if (k % 5 == 3)
            continue;
        if (k == iters - 2)
            break;
    }
    return same && sum != 0;
}

static long goto_back(int n) {
    long s = 0;
    int round = 0;
    unsigned long first = 0;
    int same = 1;
again:;
    {
        long v[n];
        if (round == 0)
            first = (unsigned long)v;
        same &= (unsigned long)v == first;
        for (int i = 0; i < n; i++)
            v[i] = i + round;
        for (int i = 0; i < n; i++)
            s += v[i];
        if (++round < 1000)
            goto again;
        if (s > 0)
            goto out;
        s = -1;
    }
out:
    return same ? s : -s;
}

static int nested(int n) {
    int total = 0;
    for (int i = 0; i < 3; i++) {
        int outer[n + i];
        outer[0] = i;
        {
            int inner[2 * n];
            inner[2 * n - 1] = outer[0] + 1;
            if (i == 1)
                continue;
            total += inner[2 * n - 1];
        }
        total += outer[0];
    }
    return total;
}

static long with_calls(int n) {
    double d[n];
    for (int i = 0; i < n; i++)
        d[i] = i * 0.5;
    long r = wide(n, 1, 2, 3, 4, 5, 6, 7, 8);
    long t = (long)(d[n - 1] * 2);
    int more[n * 2];
    for (int i = 0; i < 2 * n; i++)
        more[i] = i;
    return r + t + wide(t, r, more[1], more[2], 1, 1, 1, 1, (long)d[1]) + more[2 * n - 1];
}

static long recurse(int depth) {
    int a[depth + 1];
    for (int i = 0; i <= depth; i++)
        a[i] = depth;
    long below = depth ? recurse(depth - 1) : 0;
    long s = 0;
    for (int i = 0; i <= depth; i++)
        s += a[i];
    return s + below;
}

static long vm_typedef(int n) {
    typedef short row[n];
    int m = n;
    n = 2;
    row r;
    for (int i = 0; i < m; i++)
        r[i] = (short)(i * 3);
    long s = 0;
    for (int i = 0; i < m; i++)
        s += r[i];
    int (*p)[m] = 0;
    return s + (p == 0);
}

static long large(void) {
    int n = 400 * 1024;
    unsigned char big[n];
    for (int i = 0; i < n; i++)
        big[i] = (unsigned char)(i * 7);
    long s = 0;
    for (int i = 0; i < n; i += 13)
        s += big[i];
    return s;
}

static int in_switch(int k, int n) {
    int r = 0;
    switch (k) {
    case 0: {
        int t[n];
        t[n - 1] = 5;
        r = t[n - 1];
        break;
    }
    case 1:
        r = 7;
        break;
    default: {
        int u[n + k];
        u[0] = k;
        return u[0];
    }
    }
    return r;
}

int main(void) {
    printf("squares %ld\n", squares(10));
    printf("bound_once %ld\n", bound_once(6));
    printf("loop_reuses %d\n", loop_reuses(100000, 40));
    printf("goto_back %ld\n", goto_back(20));
    printf("nested %d\n", nested(4));
    printf("with_calls %ld\n", with_calls(9));
    printf("recurse %ld\n", recurse(30));
    printf("vm_typedef %ld\n", vm_typedef(6));
    printf("large %ld\n", large());
    printf("in_switch %d %d %d\n", in_switch(0, 3), in_switch(1, 3), in_switch(9, 3));
    return 0;
}
