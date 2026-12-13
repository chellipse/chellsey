/* Large stack frames crossing disp8 (-128) and page (4096) and 64 KiB
   boundaries, combined with incoming and outgoing stack arguments, narrow
   locals on both sides of the boundary, and address-taking (LeaFrame). */

long sink10(
    signed char a, unsigned char b, short c, unsigned short d, int e, unsigned int f,
    long g, long h, signed char *p, long *q
) {
    *p = (signed char)(*p + a);
    *q += g - h;
    return (long)a + (long)b + (long)c + (long)d + (long)e + (long)f + g + h;
}

long frame_256(
    long a0, long a1, long a2, long a3, long a4, long a5,
    long s0, long s1, long s2, long s3
) {
    signed char head = -11;
    char pad[256];
    signed char tail = -23;
    long acc = 100;
    for (int i = 0; i < 256; ++i) pad[i] = (char)(i - 128);
    long r = sink10(
        head, (unsigned char)pad[250], (short)s0, (unsigned short)s1,
        (int)s2, (unsigned int)s3, a0 + a5, a1 + a4, &tail, &acc
    );
    return r + (long)tail + acc + (long)pad[0] + (long)pad[255];
}

long frame_70k(
    long a0, long a1, long a2, long a3, long a4, long a5,
    long s0, long s1
) {
    signed char before = -5;
    int big[18000]; /* 72000 bytes: well past disp8 and 64 KiB */
    short after = -300;
    long acc = 7;

    big[0] = (int)a0;
    big[100] = (int)a5;
    big[9000] = (int)s0;
    big[17999] = (int)s1;

    int *p_first = &big[0];
    int *p_last = &big[17999];
    long r = sink10(
        before, (unsigned char)240, after, (unsigned short)50000,
        *p_first + *p_last, (unsigned int)big[9000],
        a1 + a2 + a3 + a4, (long)big[100], &before, &acc
    );
    return r + (long)before + (long)after + acc;
}

int main(void) {
    long r1 = frame_256(1, 2, 3, 4, 5, 6, -700, 40000, -80000, 3000000000u);
    long r2 = frame_70k(10, 20, 30, 40, 50, 60, 70000, 80000);
    long m = (r1 + r2) % 251;
    if (m < 0) m += 251;
    return (int)m;
}
