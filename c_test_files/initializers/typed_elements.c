/* Brace initializers meet the rest of the type system: floating elements
   converting from integer and other floating values, arrays declared through
   typedefs (an incomplete typedef'd array completed per object, never in the
   typedef itself), and attributes on initialized declarators. */
typedef int A[3];
typedef int U[];
typedef double Row[2];

int sum(const int *a, int n) {
    int s = 0;
    for (int i = 0; i < n; i++)
        s += a[i];
    return s;
}

int main(void) {
    // floating elements convert as by assignment; the rest are +0.0
    double d[] = {1, 2.5f, 3, -0.25};
    if (sizeof d != 4 * sizeof(double) || d[0] != 1.0 || d[1] != 2.5 || d[3] != -0.25)
        return 1;
    float f[4] = {1.5, 7, 0.125f};
    if (f[0] != 1.5f || f[1] != 7.0f || f[2] != 0.125f || f[3] != 0.0f)
        return 2;
    double grid[2][2] = {{0.5}, 1.5, 2};
    if (grid[0][0] != 0.5 || grid[0][1] != 0.0 || grid[1][0] != 1.5 || grid[1][1] != 2.0)
        return 3;
    int truncated[2] = {2.75, -3.5};
    if (truncated[0] != 2 || truncated[1] != -3)
        return 4;
    double big[20] = {0.5};
    double total = 0;
    for (int i = 0; i < 20; i++)
        total += big[i];
    if (total != 0.5)
        return 5;

    // typedef'd array types, complete and incomplete
    A a = {1, 2};
    if (a[2] != 0 || sizeof a != 3 * sizeof(int))
        return 6;
    U u = {1, 2, 3};
    U v = {4, 5};
    if (sizeof u != 3 * sizeof(int) || sizeof v != 2 * sizeof(int) || v[1] != 5)
        return 7;
    Row rows[2] = {{1, 2}, {3}};
    if (rows[1][0] != 3.0 || rows[1][1] != 0.0)
        return 8;
    const A k = {7, 8, 9};

    // attributes on initialized declarators (after the identifier: one
    // after `[2]` would appertain to the array type, which clang rejects)
    int w [[maybe_unused]][2] = {1, 2};
    int z[] __attribute__((unused)) = {3, 4, 5};
    [[maybe_unused]] long q[2] = {6};

    return sum(a, 3) + sum(u, 3) + sum(k, 3) + w[1] + z[2] + (int)q[0] + (int)(d[1] * 2);
}
