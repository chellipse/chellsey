/* Values carried around loops in locals: swaps and rotations (parallel
   copies on back edges once locals are SSA values), counters updated on
   some paths only, break/continue, nested loops and a loop entered with
   its variables assigned on every path before it. */
int printf(const char *, ...);

static long rotate(int n) {
    long a = 1, b = 2, c = 3, x = 4, y = 5;
    for (int i = 0; i < n; i++) {
        long t = a;
        a = b;
        b = c;
        c = t;
        t = x;
        x = y;
        y = t;
    }
    return ((((a * 16 + b) * 16 + c) * 16 + x) * 16 + y);
}

static long fib(int n) {
    long prev = 0, cur = 1;
    while (n-- > 0) {
        long next = prev + cur;
        prev = cur;
        cur = next;
    }
    return prev;
}

static int collatz(unsigned v) {
    int steps = 0, odd = 0;
    while (v != 1) {
        if (v & 1) {
            v = 3 * v + 1;
            odd++;
            continue;
        }
        v /= 2;
        if (++steps > 1000)
            break;
    }
    return steps * 100 + odd;
}

static int nested(int n) {
    int total = 0, last = -1;
    for (int i = 0; i < n; i++) {
        int row = 0;
        for (int j = 0; j <= i; j++) {
            if ((i + j) % 3 == 0)
                continue;
            row += i * j;
            if (row > 40)
                break;
            last = j;
        }
        total += row + last;
    }
    return total;
}

static int choose(int k) {
    int lo, hi;
    if (k > 0) {
        lo = k;
        hi = 2 * k;
    } else if (k < 0) {
        lo = -k;
        hi = 0;
    } else {
        lo = hi = 7;
    }
    int s = 0;
    do {
        s += lo;
        lo++;
    } while (lo <= hi);
    return s;
}

int main(void) {
    for (int n = 0; n < 7; n++)
        printf("%lx ", rotate(n));
    printf("\n%ld %ld %ld\n", fib(0), fib(10), fib(80));
    printf("%d %d %d\n", collatz(1), collatz(27), collatz(97));
    printf("%d %d\n", nested(5), nested(12));
    printf("%d %d %d\n", choose(3), choose(-4), choose(0));
    return 0;
}
