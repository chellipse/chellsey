/* Parameters reassigned in the body (eight of them, so two arrive on the
   stack), locals whose address escapes into a call beside locals that do
   not, volatile locals, and float/double locals across joins (-0.0
   included). */
int printf(const char *, ...);

static void bump(int *p, int by) { *p += by; }

static long many(char a, short b, int c, long d, unsigned char e, unsigned short f, int g,
                 long h) {
    a += 1;
    b -= 2;
    if (c > d)
        c = d;
    e = e * 3;
    f = f + 60000;
    g = -g;
    h = h + a + b + c + d + e + f + g;
    return h;
}

static int escapes(int n) {
    int kept = 0, shared = 0;
    for (int i = 0; i < n; i++) {
        kept += i;
        bump(&shared, i * 2);
        kept += shared & 3;
    }
    return kept * 1000 + shared;
}

static int volatiles(int n) {
    volatile int v = 0;
    int plain = 0;
    for (int i = 0; i < n; i++) {
        v = v + i;
        plain += v;
    }
    return plain + v;
}

static double floats(int n) {
    double sum = 0.0, sign = -0.0;
    float f = 1.5f;
    for (int i = 0; i < n; i++) {
        if (i % 2)
            sign = -sign;
        sum += f * (i + 1);
        f = f * 0.5f + 0.25f;
    }
    return sum + sign;
}

int main(void) {
    printf("%ld %ld\n", many(1, 2, 3, 4, 5, 6, 7, 8), many(-128, -300, 90, 10, 200, 7000, -5, 1L << 40));
    printf("%d %d %d\n", escapes(0), escapes(5), volatiles(6));
    printf("%.6f %.6f %g\n", floats(1), floats(6), floats(0));
    return 0;
}
