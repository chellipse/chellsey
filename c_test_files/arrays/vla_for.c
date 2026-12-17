/* Variable length arrays declared in a `for` loop's initial clause:
   lifetime spans cond, step, and body, releasing on loop exit, `break`,
   or `goto` out while staying alive across `continue` and inner jumps.
   Re-entering the `for` inside an outer loop reuses stack storage. */
int printf(const char *, ...);

static long basic_for(int n) {
    long sum = 0;
    for (int a[n], i = 0; i < (int)(sizeof a / sizeof a[0]); i++) {
        a[i] = i * 3 + 1;
        sum += a[i];
    }
    return sum;
}

static long two_vlas_and_step(int n, int m) {
    long total = 0;
    for (int a[n], b[m], i = 0; i < n; total += a[i], i++) {
        a[i] = i + 2;
        for (int j = 0; j < m; j++) {
            b[j] = j * 2;
            a[i] += b[j];
        }
    }
    return total;
}

static int reuse_across_outer_loop(int iters, int n) {
    unsigned long first = 0;
    int same = 1;
    long sum = 0;
    for (int outer = 0; outer < iters; outer++) {
        for (char buf[n], i = 0; i < 4; i++) {
            buf[0] = (char)(outer + i);
            buf[n - 1] = (char)(outer ^ i);
            if (outer == 0 && i == 0)
                first = (unsigned long)buf;
            if (i == 0)
                same &= (unsigned long)buf == first;
            int inner[n + 1];
            inner[n] = buf[0] + buf[n - 1];
            sum += inner[n];
            if (i == 1)
                continue;
            if (outer % 7 == 0 && i == 2)
                break;
        }
    }
    return same && sum != 0;
}

static long goto_out_and_inner_label(int n) {
    long acc = 0;
    for (int a[n], i = 0; i < n; i++) {
        a[i] = i + 10;
        int retry = 0;
    again:;
        {
            int tmp[n];
            tmp[0] = a[i] + retry;
            acc += tmp[0];
            if (++retry < 2)
                goto again;
            if (i == n - 2)
                goto done;
        }
    }
done:
    return acc;
}

static long matrix_for(int n, int m) {
    long s = 0;
    for (int mat[n][m], i = 0; i < n; i++) {
        for (int j = 0; j < m; j++) {
            mat[i][j] = i * 10 + j;
            s += mat[i][j];
        }
        s += (long)sizeof mat[i];
    }
    return s;
}

int main(void) {
    printf("basic %ld\n", basic_for(8));
    printf("two %ld\n", two_vlas_and_step(5, 4));
    printf("reuse %d\n", reuse_across_outer_loop(50000, 32));
    printf("goto %ld\n", goto_out_and_inner_label(6));
    printf("matrix %ld\n", matrix_for(3, 4));
    return 0;
}
