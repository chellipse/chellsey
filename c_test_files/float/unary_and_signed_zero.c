/* Unary `-` flips the sign bit (so -(0.0) is -0.0, not 0.0 - 0.0 = +0.0),
   unary `+` leaves a floating operand unpromoted, and `!` tests against 0. */

int negative(double x) { return 1.0 / x < 0; }
int fnegative(float x) { return 1.0f / x < 0; }

int main(void) {
    double z = 0.0;
    if (negative(z) || !negative(-z) || negative(-(-z))) return 1;
    float fz = 0.0f;
    if (fnegative(fz) || !fnegative(-fz)) return 2;
    double nz = -0.0;
    if (!negative(nz) || nz != 0.0) return 3;
    if (!negative(z * -1.0) || negative(nz + 0.0)) return 4;
    if (negative(0.0 - z)) return 5; /* subtraction, unlike negation, gives +0.0 */
    if (-(1.5) != -1.5 || - -2.5f != 2.5f || -3 + 0.5 != -2.5) return 6;
    double nan = z / z;
    if (-nan == -nan) return 7;
    float f = 2.5f;
    if (sizeof(+f) != 4 || sizeof(-f) != 4 || sizeof(+1.0) != 8) return 8;
    if ((!0.0) != 1 || (!-0.0) != 1 || (!0.5) != 0 || (!nan) != 0 || (!fz) != 1) return 9;
    if ((!!3.0f) != 1) return 10;
    double inf = 1.0 / z;
    if (-inf > -1e308) return 11;
    return 0;
}
