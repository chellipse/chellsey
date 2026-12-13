/* Stack alignment at calls to libc: functions taking 7, 8, and 9
   parameters have an odd arrangement of return address plus stack
   arguments, so a caller that misaligns rsp before `call` breaks libc
   routines that require 16-byte alignment (malloc/memset use SSE).
   Each arity calls malloc/memset/free (and abs/labs) and chains into
   the next. */
void *malloc(unsigned long n);
void free(void *p);
void *memset(void *s, int c, unsigned long n);
int abs(int x);
long labs(long x);

int from7(int a, int b, int c, int d, int e, int f, int g) {
    int *buf = malloc(64);
    if (!buf) return 1;
    memset(buf, 3, 64);
    int s = 0;
    for (int i = 0; i < 16; i++)
        s += buf[i];
    free(buf);
    return s + abs(-7) + (int)labs(-100L) + a + b + c + d + e + f + g;
}

int from8(int a, int b, int c, int d, int e, int f, int g, int h) {
    int *buf = malloc(32);
    if (!buf) return 2;
    memset(buf, 5, 32);
    int s = buf[7];
    free(buf);
    return from7(a, b, c, d, e, f, g) + s + h;
}

int from9(int a, int b, int c, int d, int e, int f, int g, int h, int i) {
    long *buf = malloc(64);
    if (!buf) return 3;
    memset(buf, 0, 64);
    buf[3] = 1234;
    int v = (int)buf[3];
    free(buf);
    return from8(a, b, c, d, e, f, g, h) + v + i;
}

int main(void) {
    int r = from9(1, 2, 3, 4, 5, 6, 7, 8, 9);
    return r % 251;
}
