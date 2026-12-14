/* long double objects of static storage duration with constant
   initializers (N3220 6.6p7, 6.7.10p4): the stored bytes — all 16, the ten
   x87 extended bytes and six of zero padding, dumped in hex so they are
   compared with gcc's exactly — hold the correctly rounded values, each
   long double operation and conversion rounded once from its exact result;
   long double constants also fold into float, double, integer and _Bool
   objects, and fill long double members and elements of static records
   and arrays. */
int putchar(int c);

long double tenth = 0.1L;
long double from_double = 0.1;
long double from_float = 0.1f;
long double from_u64 = 18446744073709551615UL;
long double from_i64 = -9223372036854775807LL - 1;
long double from_int = -1;
long double third = 1.0L / 3.0L;
long double two_thirds = 2.0L / 3.0L;
long double sum = 0.1L + 0.2L;
long double product = 0.1L * 3;
long double tie_down = 1.0L + 0x1p-64L;
long double tie_even = (1.0L + 0x1p-63L) + 0x1p-64L;
long double far_add = 1e4000L + 1.0L;
long double far_sub = 1.0L - 1e-4000L;
long double below_one = 1.0L - 0x1p-64L;
long double cancel = (1.0L + 0x1p-63L) - 1.0L;
long double square = 0x1.fffffffffffffffep0L * 0x1.fffffffffffffffep0L;
long double wide_div = 1e300L / 1e-300L;
long double sub_half = 0x1p-16445L / 2;
long double sub_three_halves = 0x1p-16445L * 1.5L;
long double sub_sum = 0x1p-16440L - 0x1p-16382L * 0x1p-58L;
long double overflow = 0x1.fffffffffffffffep16383L * 2;
long double pos_inf = 1.0L / 0.0L;
long double neg_inf = -1.0L / 0.0L;
long double pos_nan = 0.0L / 0.0L;
long double neg_nan = -(0.0L / 0.0L);
long double inf_minus_inf = (1.0L / 0.0L) - (1.0L / 0.0L);
long double neg_zero = -0.0L;
long double zero_sum = -0.0L + 0.0L;
long double from_tiny_double = 0x1p-1074;
long double picked = 1.5L < 2.5L ? 10.0L : 20.0L;
long double zero = 0.0L;

double d_third = 1.0L / 3.0L;
double d_tie = 1.0L + 0x1p-53L;
double d_above_tie = 1.0L + 0x1p-53L + 0x1p-63L;
double d_one = 1.0L;
double d_sub = 0x1p-1074L * 1.5L;
double d_nan = 0.0L / 0.0L;
float f_third = 1.0L / 3.0L;
float f_detour = 1.0L + 0x1p-24L + 0x1p-60L;
int truncated = 2.9L;
int neg_truncated = (int)-2.9L;
unsigned long long u_max = 0x1.fffffffffffffffep63L;
_Bool truthy = 0x1p-16445L;
_Bool nan_truthy = 0.0L / 0.0L;
int less = 1.0L < 2.0L;
int nan_ne = (0.0L / 0.0L) != (0.0L / 0.0L);
int nan_eq = (0.0L / 0.0L) == (0.0L / 0.0L);
int zeros_eq = -0.0L == 0.0L;

struct tagged { char c; long double x; int i; };
struct tagged rec = {'a', 0.1L, 7};
struct tagged recs[2] = {{1, 1.0L / 3, 2}, {.x = -0.0L}};
union lu { long double x; int i; } un = {2.5L};
long double arr[3] = {1, 2.5L, 0.1};
long double *p = &arr[2];

void hex(const void *p, int n) {
    const unsigned char *b = p;
    for (int i = n - 1; i >= 0; i--) {
        putchar("0123456789abcdef"[b[i] >> 4]);
        putchar("0123456789abcdef"[b[i] & 15]);
    }
    putchar('\n');
}

int main(void) {
    static long double local = 2.5L * 4;
    long double *all[] = {
        &tenth, &from_double, &from_float, &from_u64, &from_i64, &from_int, &third,
        &two_thirds, &sum, &product, &tie_down, &tie_even, &far_add, &far_sub,
        &below_one, &cancel, &square, &wide_div, &sub_half, &sub_three_halves,
        &sub_sum, &overflow, &pos_inf, &neg_inf, &pos_nan, &neg_nan, &inf_minus_inf,
        &neg_zero, &zero_sum, &from_tiny_double, &picked, &zero, &local,
    };
    for (int i = 0; i < (int)(sizeof all / sizeof all[0]); i++)
        hex(all[i], 16);
    hex(&d_third, 8);
    hex(&d_tie, 8);
    hex(&d_above_tie, 8);
    hex(&d_one, 8);
    hex(&d_sub, 8);
    hex(&d_nan, 8);
    hex(&f_third, 4);
    hex(&f_detour, 4);
    hex(&truncated, 4);
    hex(&neg_truncated, 4);
    hex(&u_max, 8);
    hex(&truthy, 1);
    hex(&nan_truthy, 1);
    hex(&less, 4);
    hex(&nan_ne, 4);
    hex(&nan_eq, 4);
    hex(&zeros_eq, 4);
    hex(&rec, sizeof rec);
    hex(recs, sizeof recs);
    hex(&un, sizeof un);
    hex(arr, sizeof arr);
    return *p != arr[2];
}
