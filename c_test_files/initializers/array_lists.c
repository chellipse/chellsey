/* Brace-initialized local arrays (N3220 6.7.10): full and partial lists
   (the rest zero-filled), a bound completed by the list, trailing commas,
   C23 `= {}`, element conversions, and non-constant elements evaluated
   exactly once each. */
int bump(int *n) {
    return ++*n;
}

int sum(const int *a, int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
        s += a[i];
    return s;
}

// Fill the stack below the caller's frame with garbage so the next call's
// uninitialised-looking storage is not zero by luck.
int scribble(int v) {
    int junk[64];
    for (int i = 0; i < 64; i++)
        junk[i] = v + i;
    return sum(junk, 64);
}

int partial(int k) {
    int a[8] = {k, k + 1};
    return sum(a, 8);
}

int main(void) {
    int full[3] = {1, 2, 3};
    if (sum(full, 3) != 6)
        return 1;

    scribble(-7);
    if (partial(10) != 21)
        return 2;
    scribble(99);
    if (partial(-3) != -5)
        return 3;

    int sized[] = {4, 5, 6, 7,};
    if (sizeof sized != 4 * sizeof(int) || sum(sized, 4) != 22)
        return 4;

    long zero[5] = {};
    for (int i = 0; i < 5; i++)
        if (zero[i] != 0)
            return 5;

    // elements convert as by assignment
    int wide = 257;
    unsigned char bytes[4] = {255, wide, -1, 'a'};
    if (bytes[0] != 255 || bytes[1] != 1 || bytes[2] != 255 || bytes[3] != 97)
        return 6;
    short odd[3] = {-2};
    if (odd[0] != -2 || odd[1] != 0 || odd[2] != 0)
        return 7;

    // pointers, null pointer constants, and arrays decaying in the list
    int *ptrs[4] = {full, &full[2], 0};
    if (ptrs[0] != full || *ptrs[1] != 3 || ptrs[2] || ptrs[3])
        return 8;

    // non-constant elements: each evaluated exactly once, in some order
    int n = 0;
    int calls[5] = {bump(&n), bump(&n), bump(&n) * 100};
    if (n != 3 || calls[0] + calls[1] + calls[2] / 100 != 6 || calls[3] || calls[4])
        return 9;
    int x = 4;
    int mixed[3] = {x * x, -x, x};
    if (mixed[0] != 16 || mixed[1] != -4 || mixed[2] != 4)
        return 10;

    // the declared object is in scope in its own initializer
    int self[2] = {sizeof self, 1};
    if (self[0] != 2 * sizeof(int))
        return 11;

    // qualified element types initialize like any other
    const int k[] = {5, 6};
    int *const kp[2] = {0, &x};
    if (k[1] != 6 || kp[0] || *kp[1] != 4)
        return 12;

    _Bool flags[3] = {2, 0, -1};
    return sum(full, 3) + flags[0] + flags[1] + flags[2] + sized[3];
}
