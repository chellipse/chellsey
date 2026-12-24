// std: gnu17
#include <stdarg.h>
#include <stdio.h>

static int step(int x) {
    return 100 + x;
}

static int run(int seed, int n) {
    typedef int row[n];
    row values;
    values[n - 1] = seed;
    int total = 0;
    auto int step(int);
    auto int start(int);
    int result = start(n);

    int step(int x) {
        total += x;
        return x == 0 ? 0 : start(x - 1);
    }

    int start(int x) {
        int delta = 2;
        int add(int depth) {
            if (depth > 0)
                return add(depth - 1) + delta;
            return values[n - 1] + x + (int)(sizeof(row) / sizeof(int));
        }
        return x == 0 ? add(1) : step(x) + add(2);
    }

    int sum(int a, int b, int c, int d, int e, int f, int g, ...) {
        va_list ap;
        va_start(ap, g);
        int tail = va_arg(ap, int);
        va_end(ap);
        return seed + a + b + c + d + e + f + g + tail;
    }

    int packed = sum(1, 2, 3, 4, 5, 6, 7, 8);
    printf("%d %d %d\n", result, total, packed);
    return total;
}

int main(void) {
    int first = run(10, 3);
    int second = run(20, 2);
    printf("%d %d %d\n", first, second, step(1));
    return 0;
}
