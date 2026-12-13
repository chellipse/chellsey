/* Sweep stack-argument counts across every parity (7..14 and 22 args, crossing
   the +128 disp8/disp32 boundary in both incoming [rbp+disp] and outgoing
   [rsp+disp] addressing) with empty frames, narrow locals, and 16B arrays. */

long sum7(long a, long b, long c, long d, long e, long f, long g) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7;
}

long sum8(long a, long b, long c, long d, long e, long f, long g, long h) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8;
}

long sum9(long a, long b, long c, long d, long e, long f, long g, long h, long i) {
    return a + b * 2 + c * 3 + d * 4 + e * 5 + f * 6 + g * 7 + h * 8 + i * 9;
}

long sum10(long a, long b, long c, long d, long e, long f, long g, long h, long i, long j) {
    return sum9(a, b, c, d, e, f, g, h, i) + j * 10;
}

long sum11(long a, long b, long c, long d, long e, long f, long g, long h, long i, long j, long k) {
    return sum10(a, b, c, d, e, f, g, h, i, j) + k * 11;
}

long sum12(
    long a, long b, long c, long d, long e, long f,
    long g, long h, long i, long j, long k, long l
) {
    return sum11(a, b, c, d, e, f, g, h, i, j, k) + l * 12;
}

long sum13(
    long a, long b, long c, long d, long e, long f,
    long g, long h, long i, long j, long k, long l, long m
) {
    return sum12(a, b, c, d, e, f, g, h, i, j, k, l) + m * 13;
}

long sum14(
    long a, long b, long c, long d, long e, long f,
    long g, long h, long i, long j, long k, long l, long m, long n
) {
    return sum13(a, b, c, d, e, f, g, h, i, j, k, l, m) + n * 14;
}

/* 22 args => 16 stack args: offsets [rsp+0..rsp+120] and [rbp+16..rbp+136]
   cross the signed disp8 (+127) boundary. */
long sum22(
    signed char a0, unsigned char a1, short a2, unsigned short a3, int a4, unsigned int a5,
    signed char s0, unsigned char s1, short s2, unsigned short s3, int s4, unsigned int s5,
    long s6, long s7, signed char s8, unsigned char s9, short s10, unsigned short s11,
    int s12, unsigned int s13, _Bool s14, long s15
) {
    return (long)a0 * 1 + (long)a1 * 2 + (long)a2 * 3 + (long)a3 * 4 + (long)a4 * 5 + (long)a5 * 6
         + (long)s0 * 7 + (long)s1 * 8 + (long)s2 * 9 + (long)s3 * 10 + (long)s4 * 11 + (long)s5 * 12
         + s6 * 13 + s7 * 14 + (long)s8 * 15 + (long)s9 * 16 + (long)s10 * 17 + (long)s11 * 18
         + (long)s12 * 19 + (long)s13 * 20 + (long)s14 * 21 + s15 * 22;
}

/* Empty-local callers for odd and even stack-arg counts. */
long empty_call7(void) { return sum7(1, 2, 3, 4, 5, 6, 7); }
long empty_call8(void) { return sum8(1, 2, 3, 4, 5, 6, 7, 8); }
long empty_call9(void) { return sum9(1, 2, 3, 4, 5, 6, 7, 8, 9); }
long empty_call10(void) { return sum10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10); }

/* 1-byte local + odd/even stack-arg calls. */
long tiny_local_calls(void) {
    signed char x = -9;
    return sum7(x, 2, 3, 4, 5, 6, 7)
         + sum8(x, 2, 3, 4, 5, 6, 7, 8)
         + sum11(x, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11)
         + sum12(x, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12);
}

/* 16-byte aligned local array + stack-arg calls. */
long aligned_array_calls(void) {
    char buf[32];
    for (int i = 0; i < 32; ++i) buf[i] = (char)(i - 16);
    long r = sum13(
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5],
        buf[6], buf[7], buf[8], buf[9], buf[10], buf[11], buf[12]
    );
    r += sum14(
        buf[13], buf[14], buf[15], buf[16], buf[17], buf[18],
        buf[19], buf[20], buf[21], buf[22], buf[23], buf[24], buf[25], buf[26]
    );
    r += sum22(
        (signed char)-3, (unsigned char)250, (short)-500, (unsigned short)60000, -70000, 3000000000u,
        (signed char)-7, (unsigned char)200, (short)-1200, (unsigned short)50000, -90000, 3500000000u,
        -10000000000l, 10000000000l, (signed char)-128, (unsigned char)255, (short)-32768,
        (unsigned short)65535, -2000000000, 4000000000u, (_Bool)0x100000000l, -123456789l
    );
    return r + buf[31];
}

int main(void) {
    long total = empty_call7() + empty_call8() + empty_call9() + empty_call10()
               + tiny_local_calls() + aligned_array_calls();
    long m = total % 251;
    if (m < 0) m += 251;
    return (int)m;
}
