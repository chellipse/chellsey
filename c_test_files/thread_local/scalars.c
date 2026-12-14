// Reads, writes, updates, and address-taking across every scalar type in
// .tdata and .tbss, including pointers initialized to static addresses.

int global_target = 321;
static int helper_fn(int x) { return x * 3 + 1; }

_Thread_local _Bool tl_bool = 1;
_Thread_local char tl_char = 'A';
_Thread_local signed char tl_schar = -12;
_Thread_local unsigned char tl_uchar = 200;
_Thread_local short tl_short = -1234;
_Thread_local unsigned short tl_ushort = 50000;
_Thread_local int tl_int = -100000;
_Thread_local unsigned int tl_uint = 3000000000U;
_Thread_local long tl_long = -1000000000000L;
_Thread_local unsigned long tl_ulong = 123456789012345UL;
_Thread_local long long tl_llong = -9000000000000000LL;
_Thread_local unsigned long long tl_ullong = 18000000000000000000ULL;
_Thread_local float tl_f32 = 1.5f;
_Thread_local double tl_f64 = -2.25;
_Thread_local long double tl_f80 = 3.75L;
_Thread_local int *tl_ptr = &global_target;
_Thread_local int (*tl_fn)(int) = helper_fn;
_Thread_local const char *tl_str = "tls-str";

_Thread_local _Bool z_bool;
_Thread_local signed char z_schar;
_Thread_local short z_short;
_Thread_local int z_int;
_Thread_local long z_long;
_Thread_local float z_f32;
_Thread_local double z_f64;
_Thread_local long double z_f80;
_Thread_local void *z_ptr;

int main(void) {
    if (!tl_bool) return 1;
    if (tl_char != 'A') return 2;
    if (tl_schar != -12) return 3;
    if (tl_uchar != 200) return 4;
    if (tl_short != -1234) return 5;
    if (tl_ushort != 50000) return 6;
    if (tl_int != -100000) return 7;
    if (tl_uint != 3000000000U) return 8;
    if (tl_long != -1000000000000L) return 9;
    if (tl_ulong != 123456789012345UL) return 10;
    if (tl_llong != -9000000000000000LL) return 11;
    if (tl_ullong != 18000000000000000000ULL) return 12;
    if (tl_f32 != 1.5f) return 13;
    if (tl_f64 != -2.25) return 14;
    if (tl_f80 != 3.75L) return 15;
    if (tl_ptr != &global_target || *tl_ptr != 321) return 16;
    if (tl_fn(10) != 31) return 17;
    if (tl_str[0] != 't' || tl_str[4] != 's') return 18;

    if (z_bool || z_schar != 0 || z_short != 0 || z_int != 0 || z_long != 0) return 19;
    if (z_f32 != 0.0f || z_f64 != 0.0 || z_f80 != 0.0L || z_ptr != 0) return 20;

    // Mutations and compound updates on every scalar width.
    tl_bool = 0;
    tl_schar -= 5;
    tl_uchar += 10;
    tl_short += 234;
    tl_ushort -= 1000;
    tl_int /= 10;
    tl_uint += 5U;
    tl_long += 1L;
    tl_ulong -= 45UL;
    tl_llong += 100LL;
    tl_ullong -= 1ULL;
    tl_f32 += 0.5f;
    tl_f64 *= -2.0;
    tl_f80 += 1.25L;
    z_schar = -5;
    z_f80 = -4.5L;
    z_ptr = &tl_int;

    if (tl_bool != 0) return 21;
    if (tl_schar != -17 || tl_uchar != 210) return 22;
    if (tl_short != -1000 || tl_ushort != 49000) return 23;
    if (tl_int != -10000 || tl_uint != 3000000005U) return 24;
    if (tl_long != -999999999999L || tl_ulong != 123456789012300UL) return 25;
    if (tl_llong != -8999999999999900LL || tl_ullong != 17999999999999999999ULL) return 26;
    if (tl_f32 != 2.0f || tl_f64 != 4.5 || tl_f80 != 5.0L) return 27;
    if (z_schar != -5 || z_f80 != -4.5L || *(int *)z_ptr != -10000) return 28;
    return 0;
}
