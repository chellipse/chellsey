// `void` functions: called for their side effects as statements, ending by
// falling off the end or by a bare `return;`, declared ahead of their
// definition, recursive, and calling libc's `free`. The call defines no
// result. Returns 0.

void *malloc(unsigned long size);
void free(void *p);

void later(int *p);

void bump(int *p) {
    *p += 1;
}

void add_n(int *p, int n) {
    if (n <= 0)
        return;
    *p += n;
}

void count_down(int *p, int n) {
    if (n == 0) return;
    *p = *p * 10 + n;
    count_down(p, n - 1);
}

void fill(long *buf, int n, long v) {
    for (int i = 0; i < n; i++) {
        if (i == 3) {
            buf[i] = -1;
            continue;
        }
        buf[i] = v + i;
    }
}

void nothing(void) {
}

int main(void) {
    int x = 0;
    bump(&x);
    bump(&x);
    if (x != 2) return 1;

    add_n(&x, 0);
    add_n(&x, -4);
    add_n(&x, 5);
    if (x != 7) return 2;

    int digits = 0;
    count_down(&digits, 4);
    if (digits != 4321) return 3;

    later(&x);
    if (x != 107) return 4;

    nothing();

    // in a `for` step
    int steps = 0;
    for (int i = 0; i < 5; bump(&i))
        steps++;
    if (steps != 5) return 5;

    long *buf = malloc(6 * 8);
    fill(buf, 6, 100);
    if (buf[0] != 100 || buf[3] != -1 || buf[5] != 105) return 6;
    free(buf);

    return 0;
}

void later(int *p) {
    *p += 100;
}
