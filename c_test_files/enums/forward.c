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
    return 0;
}
