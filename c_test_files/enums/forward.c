// GNU forward-declared enums completed before use, at file and block scope.
enum Fwd;
enum Fwd g_fwd;
enum Fwd *g_ptr = &g_fwd;
enum Fwd { F_ZERO = 0, F_TEN = 10, F_TWENTY = 20 };

static int classify(void) {
    switch (g_fwd) {
        case F_ZERO: return 0;
        case F_TEN: return 1;
        case F_TWENTY: return 2;
        default: return -1;
    }
}

int main(void) {
    // A pointer to an incomplete enum, completed later in this scope.
    enum E *p;
    enum E { A = 42 };
    enum E x = A;
    p = &x;
    if (*p != 42) return 1;
    if (sizeof(*p) != 4 || sizeof(enum E) != 4) return 2;
    enum E arr[3];
    arr[1] = A + 1;
    p = &arr[0];
    if (*(p + 1) != 43) return 3;

    // File-scope forward-declared enum completed before switch/arithmetic/cast.
    if (classify() != 0) return 4;
    *g_ptr = F_TWENTY;
    if (classify() != 2) return 5;
    if (!g_fwd || (int)g_fwd != 20 || g_fwd + 5 != 25) return 6;
    g_fwd = (enum Fwd)F_TEN;
    if (classify() != 1) return 7;
    return 0;
}
