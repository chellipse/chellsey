/* Floating comparisons are IEEE comparisons: every ordered predicate and
   `==` is false when an operand is NaN, `!=` is true; -0.0 equals 0.0; and
   NaN-valued conditions are "unequal to 0", so they count as true. */

int lt(double a, double b) { return a < b; }
int le(double a, double b) { return a <= b; }
int gt(double a, double b) { return a > b; }
int ge(double a, double b) { return a >= b; }
int eq(double a, double b) { return a == b; }
int ne(double a, double b) { return a != b; }
int flt(float a, float b) { return a < b; }
int feq(float a, float b) { return a == b; }
int fne(float a, float b) { return a != b; }

int all_preds(double a, double b) {
    return lt(a, b) | le(a, b) << 1 | gt(a, b) << 2 | ge(a, b) << 3 | eq(a, b) << 4 |
           ne(a, b) << 5;
}

int main(void) {
    double zero = 0.0;
    double nan = zero / zero;
    double inf = 1.0 / zero;
    float fnan = (float)nan;

    if (all_preds(1.0, 2.0) != (1 | 2 | 32)) return 1;
    if (all_preds(2.0, 1.0) != (4 | 8 | 32)) return 2;
    if (all_preds(1.0, 1.0) != (2 | 8 | 16)) return 3;
    if (all_preds(nan, 1.0) != 32) return 4;
    if (all_preds(1.0, nan) != 32) return 5;
    if (all_preds(nan, nan) != 32) return 6;
    if (all_preds(-0.0, 0.0) != (2 | 8 | 16)) return 7;
    if (all_preds(-inf, inf) != (1 | 2 | 32)) return 8;
    if (all_preds(inf, inf) != (2 | 8 | 16)) return 9;
    if (flt(fnan, 1.0f) || feq(fnan, fnan) || !fne(fnan, fnan)) return 10;
    if (!flt(-1.0f, 1.0f) || !feq(0.5f, 0.5f) || fne(0.5f, 0.5f)) return 11;

    /* comparisons used directly as values and conditions */
    int n = (nan < 1.0) + (nan > 1.0) + (nan == nan) + (nan != nan) * 10;
    if (n != 10) return 12;
    if (nan) {
    } else {
        return 13;
    }
    if (!nan) return 14;
    if (!(nan && 1)) return 15;
    if (!(0.0 || nan)) return 16;
    if (-0.0) return 17;
    if ((!-0.0) != 1) return 18;
    int count = 0;
    for (double d = 3.0; d; d = d - 1.0)
        count++;
    if (count != 3) return 19;
    while (nan) {
        count++;
        break;
    }
    if (count != 4) return 20;
    if ((nan ? 1 : 2) != 1 || (0.0 ? 1 : 2) != 2) return 21;
    /* mixed integer / floating comparison converts the integer: 2^24 + 1
       becomes the float 2^24, as does the float sum */
    if (!(3 < 3.5) || 3 == 3.5 || 16777217 != 16777216.0f + 1.0f) return 22;
    if (!(-1 < 0.5) || (unsigned)1 > 1.5) return 23;
    return 0;
}
