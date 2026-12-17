/* Variable length arrays inside GNU statement expressions: scalar,
   aggregate, and void results, nested statement expressions, stack reuse
   when evaluated in a loop, early `break`/`continue`/`goto` out of the
   statement expression, and a VLA bound computed by a statement expression
   that allocates its own VLA. */
int printf(const char *, ...);

struct Pair {
    int a;
    long b;
};

static long sum_wide(long a, long b, long c, long d, long e, long f, long g, long h) {
    return a + 2 * b + 3 * c + 4 * d + 5 * e + 6 * f + 7 * g + 8 * h;
}

static long scalar_and_nested(int n) {
    long x = ({
        int a[n];
        for (int i = 0; i < n; i++)
            a[i] = i + 1;
        long inner = ({
            int b[n + 2];
            for (int j = 0; j < n + 2; j++)
                b[j] = j * 2;
            b[n + 1] + a[n - 1];
        });
        inner + (long)sizeof a;
    });
    return x;
}

static struct Pair agg_result(int n) {
    return ({
        struct Pair rows[n];
        for (int i = 0; i < n; i++) {
            rows[i].a = i * 3;
            rows[i].b = (long)i * 100 + 7;
        }
        rows[n - 1];
    });
}

static int loop_reuse_and_void(int iters, int n) {
    unsigned long first = 0;
    int same = 1;
    long acc = 0;
    for (int k = 0; k < iters; k++) {
        ({
            char tmp[n];
            tmp[0] = (char)k;
            tmp[n - 1] = (char)(k ^ 5);
            if (k == 0)
                first = (unsigned long)tmp;
            same &= (unsigned long)tmp == first;
            acc += tmp[0] + tmp[n - 1];
        });
    }
    return same && acc != 0;
}

static long exits_and_bound(int n) {
    long total = 0;
    for (int i = 0; i < 6; i++) {
        int v = ({
            int a[n + i];
            a[0] = i * 10;
            if (i == 2)
                continue;
            if (i == 4)
                break;
            a[0] + 1;
        });
        total += v;
    }

    int outer[n][({
        int t[n + 1];
        t[n] = n + 2;
        t[n];
    })];
    outer[n - 1][n + 1] = 42;
    total += (long)sizeof outer + outer[n - 1][n + 1];

    long call_res = sum_wide(
        ({
            int x[n];
            x[0] = 3;
            x[0];
        }),
        ({
            int y[n + 3];
            y[n + 2] = 5;
            y[n + 2];
        }),
        1, 2, 3, 4, 5, 6);
    total += call_res;

    ({
        int g[n];
        g[0] = 9;
        total += g[0];
        if (n > 0)
            goto done;
    });
    total = -1;
done:
    return total;
}

int main(void) {
    printf("scalar %ld\n", scalar_and_nested(6));
    struct Pair p = agg_result(5);
    printf("agg %d %ld\n", p.a, p.b);
    printf("reuse %d\n", loop_reuse_and_void(50000, 48));
    printf("exits %ld\n", exits_and_bound(4));
    return 0;
}
