/* Multi-dimensional array initializers (N3220 6.7.10p21, EXAMPLEs 4–6):
   fully braced rows, brace elision filling rows in order, mixes of both,
   partially braced rows zero-filling the rest of the row, and an outer bound
   completed by an elided list. */
int check(const int *flat, const int *want, int n) {
    for (int i = 0; i < n; i++)
        if (flat[i] != want[i])
            return i + 1;
    return 0;
}

int main(void) {
    int braced[2][3] = {{1, 2, 3}, {4, 5, 6}};
    int elided[2][3] = {1, 2, 3, 4, 5, 6};
    int want[6] = {1, 2, 3, 4, 5, 6};
    if (check(&braced[0][0], want, 6) || check(&elided[0][0], want, 6))
        return 1;

    // `{1}` covers only row 0; the remaining rows elide from 2
    int rows[3][2] = {{1}, 2, 3, 4};
    int want_rows[6] = {1, 0, 2, 3, 4, 0};
    if (check(&rows[0][0], want_rows, 6))
        return 2;

    // EXAMPLE 5: the first column only
    int col[4][3] = {{1}, {2}, {3}, {4}};
    int want_col[12] = {1, 0, 0, 2, 0, 0, 3, 0, 0, 4, 0, 0};
    if (check(&col[0][0], want_col, 12))
        return 3;

    // an outer unknown bound counts whole elided rows, rounding up
    int open[][3] = {1, 2, 3, 4};
    if (sizeof open != 2 * sizeof open[0] || open[1][0] != 4 || open[1][2] != 0)
        return 4;

    // three dimensions, braces at every level, at some, and at none
    int cube[2][2][2] = {{{1, 2}, {3, 4}}, {5, 6, 7}};
    int want_cube[8] = {1, 2, 3, 4, 5, 6, 7, 0};
    if (check(&cube[0][0][0], want_cube, 8))
        return 5;
    int slabs[2][2][2] = {{1, 2, 3}, 4, 5, {6}};
    int want_slabs[8] = {1, 2, 3, 0, 4, 5, 6, 0};
    if (check(&slabs[0][0][0], want_slabs, 8))
        return 6;

    // empty inner braces zero a whole row; trailing commas at every level
    char grid[3][2] = {{'a', 'b',}, {}, {'c',},};
    if (grid[0][1] != 'b' || grid[1][0] || grid[1][1] || grid[2][0] != 'c' || grid[2][1])
        return 7;

    // arrays of pointers to arrays
    int (*rowp[2])[3] = {&braced[1], &elided[0]};
    return (*rowp[0])[2] + (*rowp[1])[0] + cube[1][1][0] + sizeof open / sizeof(int);
}
