/* A floating constant that is the immediate operand of a cast to an integer
   type is allowed in an integer constant expression (6.6p6): case labels,
   array bounds, and static assertions fold it, truncated toward zero. */

int classify(int v) {
    switch (v) {
    case (int)1.9:
        return 10;
    case -(int)2.5f:
        return 20;
    case (unsigned char)255.75:
        return 30;
    case (int)0x1.8p4:
        return 40;
    case (_Bool)0.25 + 4:
        return 50;
    default:
        return 0;
    }
}

int main(void) {
    int arr[(int)3.99];
    long big[(long)1e2 / 50];
    _Static_assert((int)1.9 == 1, "truncates");
    _Static_assert((unsigned long long)1e19 == 10000000000000000000ULL, "u64 range");
    _Static_assert((_Bool)0.0 == 0 && (_Bool)1e-300 == 1, "bool tests against 0");
    _Static_assert(sizeof(1.0f) == 4, "sizeof needs no evaluation");
    if (sizeof arr != 3 * sizeof(int) || sizeof big != 2 * sizeof(long)) return 1;
    if (classify(1) != 10 || classify(-2) != 20 || classify(255) != 30) return 2;
    if (classify(24) != 40 || classify(5) != 50 || classify(2) != 0) return 3;
    return 0;
}
