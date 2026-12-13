/* Parallel-move / argument permutation hazards (rotating all 6 register args
   and stack args into each other's positions) interleaved with div/rem/shift
   instructions that clobber rax, rcx, and rdx. */

unsigned long combine10(
    long a0, long a1, long a2, long a3, long a4, long a5,
    long s0, long s1, long s2, long s3
) {
    return (unsigned long)a0 * 1ul + (unsigned long)a1 * 3ul + (unsigned long)a2 * 5ul
         + (unsigned long)a3 * 7ul + (unsigned long)a4 * 11ul + (unsigned long)a5 * 13ul
         + (unsigned long)s0 * 17ul + (unsigned long)s1 * 19ul + (unsigned long)s2 * 23ul
         + (unsigned long)s3 * 29ul;
}

unsigned long rotate_args(
    long a0, long a1, long a2, long a3, long a4, long a5,
    long s0, long s1, long s2, long s3
) {
    unsigned long r1 = combine10(a1, a2, a3, a4, a5, s0, s1, s2, s3, a0);
    unsigned long r2 = combine10(s3, s2, s1, s0, a5, a4, a3, a2, a1, a0);
    unsigned long r3 = combine10(a0, a0, a0, a0, a0, a0, a0, a0, a0, a0);
    return r1 - r2 + r3;
}

unsigned long div_shift_args(
    int si, unsigned int ui, long sl, unsigned long ul, int sh32, int sh64
) {
    /* Every argument expression clobbers rdx (div/rem) or rcx (shift), including
       arguments destined for rdx (arg 2) and rcx (arg 3) and stack slots. */
    return combine10(
        (long)(si / 3),
        (long)(si % 3),
        (long)(ui / 5u),
        (long)(ui % 5u),
        sl / 7l,
        sl % 7l,
        (long)(ul / 11ul),
        (long)(ul % 11ul),
        (long)(si >> sh32) + (long)(ui >> sh32),
        (sl >> sh64) + (long)(ul >> sh64) + (long)(ul << 2)
    );
}

int main(void) {
    unsigned long a = rotate_args(1, -2, 3, -4, 5, -6, 7, -8, 9, -10);
    unsigned long b = div_shift_args(
        -2147483647 - 1,
        4294967295u,
        -9223372036854775807l - 1l,
        18446744073709551615ul,
        3,
        5
    );
    unsigned long c = div_shift_args(-1000001, 3000000001u, -500000000000l, 9000000000000ul, 0, 63);
    /* Nested call where inner has MORE stack args than outer and vice versa. */
    unsigned long d = combine10(
        (long)(rotate_args(2, 3, 5, 7, 11, 13, 17, 19, 23, 29) % 97ul),
        (long)(b % 89ul),
        (long)(c % 83ul),
        (long)(a % 79ul),
        1, 2, 3, 4, 5,
        (long)(div_shift_args(-77, 77u, -777l, 777ul, 1, 2) % 73ul)
    );
    return (int)((a + b + c + d) % 251ul);
}
