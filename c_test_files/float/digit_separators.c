// std: c23
/* C23 digit separators inside floating constants: in the significand's
   digits (decimal or hex) and the exponent's. */

int main(void) {
    if (1'000.5 != 1000.5) return 1;
    if (0.000'001 != 1e-6) return 2;
    if (1e1'0 != 1e10) return 3;
    if (0x1'0p0 != 16.0 || 0xf'f.8p0f != 255.5f) return 4;
    if (6.022'140'76e2'3 != 6.02214076e23) return 5;
    return 0;
}
