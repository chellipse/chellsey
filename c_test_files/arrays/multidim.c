// ME-8 batch 3: arrays of arrays. `m[i]` is itself an array, which decays
// to a pointer to its first element rather than being loaded; row strides
// come from the element array's size. Returns 66.

int main(void) {
    int m[3][4];
    for (int i = 0; i < 3; i++)
        for (int j = 0; j < 4; j++)
            m[i][j] = i * 10 + j;

    if (m[0][0] != 0 || m[1][2] != 12 || m[2][3] != 23) return 1;

    // Each decayed element pointer stays within its own row. Row pointers
    // can traverse the outer array, including its one-past pointer.
    for (int i = 0; i < 3; i++) {
        int *row = m[i];
        for (int j = 0; j < 4; j++)
            if (row[j] != i * 10 + j) return 2;
    }
    if ((m + 3) - m != 3) return 3;

    // stepping a decayed row pointer moves a whole row (16 bytes)
    if ((long)(m + 1) - (long)m != 16) return 4;
    if (&m[2] - &m[0] != 2) return 5;
    if (*(*(m + 2) + 1) != 21) return 6;

    // A 3-D array, read through a decayed pointer to each innermost row.
    char c[2][3][4];
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 3; j++)
            for (int k = 0; k < 4; k++)
                c[i][j][k] = i * 12 + j * 4 + k;
    for (int i = 0; i < 2; i++)
        for (int j = 0; j < 3; j++) {
            char *row = c[i][j];
            for (int k = 0; k < 4; k++)
                if (row[k] != i * 12 + j * 4 + k) return 7;
        }
    if ((long)(c + 1) - (long)c != 12) return 8;
    if ((long)(c[1] + 1) - (long)c[1] != 4) return 9;

    return m[2][1] + c[1][2][1] + 24;
}
