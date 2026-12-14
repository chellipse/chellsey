/* The types floating operations produce (checked with `sizeof`), `?:`
   balancing a floating arm with an integer or narrower floating arm, and
   floating locals, parameters, and pointers. */

double scale(double *p, int n, double k) {
    double s = 0;
    for (int i = 0; i < n; i++) {
        p[i] = p[i] * k;
        s += p[i];
    }
    return s;
}

int main(void) {
    if (sizeof(float) != 4 || sizeof(double) != 8) return 1;
    if (_Alignof(float) != 4 || _Alignof(double) != 8) return 2;
    float f3[3];
    double d2[2];
    if (sizeof f3 != 12 || sizeof d2 != 16) return 3;
    float f = 1.0f;
    char c = 1;
    long long ll = 1;
    if (sizeof(f + 1) != 4 || sizeof(f + 1.0) != 8 || sizeof(c * 1.0f) != 4) return 4;
    if (sizeof(ll + f) != 4 || sizeof(f < 1.0) != sizeof(int)) return 5;
    if (sizeof(1 ? 1 : 1.0f) != 4 || sizeof(1 ? f : 2.0) != 8) return 6;
    /* `?:` converts both arms to the common type, so the int arm is a float */
    int which = 0;
    double r = which ? 1.5 : 7;
    if (r != 7.0) return 7;
    float g = which ? 1 : 0.1;
    if (g != 0.1f) return 8;
    if ((which ? 16777217 : 0.5f) != 0.5f) return 9;
    if ((1 ? 16777217 : 0.5f) != 16777216.0f) return 10;

    double data[3];
    data[0] = 1;
    data[1] = 2;
    data[2] = 3.5;
    if (scale(data, 3, 2) != 13.0 || data[2] != 7.0) return 11;
    double *p = data;
    p++;
    if (*p != 4.0 || p[1] != 7.0 || p - data != 1) return 12;
    float *fp = f3;
    *fp = 1.25f;
    f3[1] = *fp + 1;
    f3[2] = f3[0] + f3[1];
    if (f3[2] != 3.5f) return 13;
    void *v = &f;
    float *back = v;
    *back = 9.0f;
    if (f != 9.0f) return 14;
    const double k = 2.5;
    volatile float vf = 0.5f;
    if (k * vf != 1.25) return 15;
    return 0;
}
