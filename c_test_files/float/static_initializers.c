/* `float`/`double` objects of static storage duration with constant
   initializers (N3220 6.6p7, 6.7.10p4): the stored bytes — dumped in hex,
   so they are compared with gcc's exactly — are the correctly rounded
   values, each operation and conversion rounded once in its own type
   (FLT_EVAL_METHOD 0); a floating value converted to an integer
   truncates toward zero (6.3.1.4p1). */
int putchar(int c);

float f_from_double = 1.1;
float f_literal = 1.1f;
double d_tenth = 0.1;
double d_round_even = 9007199254740993;
float f_round_int = 16777217;
float f_from_u64 = 18446744073709551615UL;
double d_from_u64 = 18446744073709551615UL;
double neg_zero = -0.0;
double zero_d = 0.0;
float tiny = 1e-45f;
float f_sum = 0.1f + 0.2f;
double d_third = 1.0 / 3.0;
double mixed = 1 + 0.5f;
double from_char = 'a';
double picked = 1.5 < 2.5 ? 10.0 : 20.0;
double neg_expr = -(2.0 * 0.75);
int truncated = 3.99;
int neg_truncated = (int)-2.7;
unsigned big_unsigned = 4294967295.0;
_Bool truthy = 0.5;
int either = 0.0 || 2.5;
int not_zero = !0.0;
static const double table_entry = 2.0 / 8.0;
float *pf = &f_sum;

void hex(const void *p, int n) {
    const unsigned char *b = p;
    for (int i = n - 1; i >= 0; i--) {
        putchar("0123456789abcdef"[b[i] >> 4]);
        putchar("0123456789abcdef"[b[i] & 15]);
    }
    putchar('\n');
}

int main(void) {
    static float local = 2.5f * 4;
    hex(&f_from_double, 4);
    hex(&f_literal, 4);
    hex(&d_tenth, 8);
    hex(&d_round_even, 8);
    hex(&f_round_int, 4);
    hex(&f_from_u64, 4);
    hex(&d_from_u64, 8);
    hex(&neg_zero, 8);
    hex(&zero_d, 8);
    hex(&tiny, 4);
    hex(&f_sum, 4);
    hex(&d_third, 8);
    hex(&mixed, 8);
    hex(&from_char, 8);
    hex(&picked, 8);
    hex(&neg_expr, 8);
    hex(&table_entry, 8);
    hex(&local, 4);
    if (truncated != 3 || neg_truncated != -2 || big_unsigned != 4294967295u)
        return 1;
    if (!truthy || either != 1 || not_zero != 1 || *pf != f_sum)
        return 2;
    local += 1.0f;
    return (int)local; /* 11 */
}
