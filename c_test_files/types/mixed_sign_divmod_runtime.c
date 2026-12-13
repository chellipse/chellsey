/* Division and remainder with mixed signedness at run time (6.5.5 with
   6.3.1.8): the usual arithmetic conversions decide the operation's type
   before either operand is touched, so `unsigned / int` divides in
   unsigned (the negative divisor converts to a huge unsigned value),
   while `long long / unsigned long` balances to unsigned long long.
   Division truncates toward zero and the remainder takes the dividend's
   sign (6.5.5p6). Operands arrive through parameters so nothing here is
   constant-folded. */
unsigned int udiv(unsigned int u, int i) { return u / i; }
unsigned int urem(unsigned int u, int i) { return u % i; }
unsigned long long ulldiv(long long a, unsigned long b) { return a / b; }
long long lldiv(long long a, int b) { return a / b; }
long long llrem(long long a, long long b) { return a % b; }

int main(void) {
    /* -2 converts to 4294967294u, so the quotient is 0, not -5 */
    if (udiv(10u, -2) != 0u) {
        return 1;
    }
    /* -1 converts to UINT_MAX: UINT_MAX / UINT_MAX = 1 */
    if (udiv(4294967295u, -1) != 1u) {
        return 2;
    }
    if (urem(10u, -3) != 10u) {
        return 3;
    }
    if (urem(10u, -7) != 3u) {
        return 4;
    }
    /* long long vs unsigned long -> unsigned long long:
       (2^64 - 7) / 2 = 9223372036854775804 */
    if (ulldiv(-7LL, 2ul) != 9223372036854775804ull) {
        return 5;
    }
    /* signed/signed: truncation toward zero, remainder follows dividend */
    if (lldiv(-7LL, 2) != -3LL) {
        return 6;
    }
    if (llrem(-100LL, 7LL) != -2LL) {
        return 7;
    }
    if (llrem(100LL, -7LL) != 2LL) {
        return 8;
    }
    if (llrem(-100LL, -7LL) != -2LL) {
        return 9;
    }
    return 42;
}
