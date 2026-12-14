/* Compound assignment and `++`/`--` with floating operands (6.5.16.2,
   6.5.2.4): the computation happens in the floating common type, then
   converts back to the lvalue's type; through pointers and array elements
   the address is evaluated once. */

int main(void) {
    double d = 1.5;
    d += 2;
    d -= 0.25;
    d *= 4;
    d /= 3;
    if (d != 13.0 / 3) return 1;

    float f = 1.0f;
    float old = f++;
    if (old != 1.0f || f != 2.0f) return 2;
    if (++f != 3.0f || f-- != 3.0f || --f != 1.0f) return 3;
    f = 16777216.0f;
    f++; /* computed in float: 2^24 + 1 rounds back to 2^24 */
    if (f != 16777216.0f) return 4;
    f += 1.0; /* computed in double, then rounded to float */
    if (f != 16777216.0f) return 5;
    f += 3.0;
    if (f != 16777220.0f) return 6;

    /* integer lvalues with a floating right operand */
    int i = 7;
    i *= 1.5; /* 10.5 -> 10 */
    if (i != 10) return 7;
    i /= 0.3; /* 33.33... -> 33 */
    if (i != 33) return 8;
    i -= 0.5; /* 32.5 -> 32 */
    if (i != 32) return 9;
    unsigned u = 10;
    u /= 4.0;
    if (u != 2) return 10;
    char c = 'a';
    c += 1.9;
    if (c != 'b') return 11;
    _Bool b = 0;
    b += 0.25; /* 0.25 converts to 1 */
    if (b != 1) return 12;
    long long big = 1LL << 53;
    big += 1.0; /* 2^53 + 1 is not a double: stays 2^53 */
    if (big != 1LL << 53) return 13;

    /* arrays and pointers */
    double arr[4];
    for (int k = 0; k < 4; k++)
        arr[k] = k * 0.5;
    int idx = 0;
    arr[idx++] += 10; /* the index is evaluated once */
    if (idx != 1 || arr[0] != 10.0) return 14;
    double *p = &arr[3];
    *p *= *p;
    (*p)--;
    if (arr[3] != 1.25) return 15;
    float fa[3];
    fa[0] = 0.1f;
    fa[1] = fa[0] * 3;
    fa[2] = fa[1]++;
    if (fa[2] != 0.1f * 3 || fa[1] != fa[2] + 1) return 16;
    float *fp = fa;
    fp[1] -= fp[0];
    *(fp + 2) /= 2;
    if (fa[1] != (0.1f * 3 + 1) - 0.1f || fa[2] != 0.1f * 3 / 2) return 17;
    float x = 1.0f;
    double y = (x += 0.5f) * 2; /* the value of an assignment */
    if (y != 3.0 || x != 1.5f) return 18;
    return 0;
}
