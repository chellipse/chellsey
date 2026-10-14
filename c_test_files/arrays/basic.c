// ME-8 batch 3: a local array's elements are distinct objects, written and
// read through subscripts in loops. Returns 73.

int main(void) {
    int a[10];
    for (int i = 0; i < 10; i++)
        a[i] = i * i;

    int sum = 0;
    for (int i = 0; i < 10; i++)
        sum += a[i];
    if (sum != 285) return 1;

    // elements update in place and don't disturb their neighbours
    a[3] += 100;
    a[4]++;
    --a[5];
    if (a[2] != 4 || a[3] != 109 || a[4] != 17 || a[5] != 24 || a[6] != 36) return 2;

    // i[a] is a[i]; a computed index is evaluated once
    int j = 0;
    a[j++] = 7;
    if (j != 1 || 0[a] != 7 || a[1] != 1) return 3;

    // reverse in place
    int hi = 9;
    for (int lo = 0; lo < hi; lo++, hi--) {
        int t = a[lo];
        a[lo] = a[hi];
        a[hi] = t;
    }
    if (a[0] != 81 || a[9] != 7 || a[5] != 17) return 4;

    return a[1] + a[9] + 2;
}
